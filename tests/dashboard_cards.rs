//! 網頁後台「E 名片」 (10-21, 1.1 補五十五): 名片呼叫名單, the 尊貴 and 普通
//! lists with their titles, the artwork per layout with the built-in
//! gallery, and a card drawn for the page — each change the Telegram menus'
//! own (the same checks, edits and records, marked `source: web`), nothing
//! queued or sent for a preview.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        cards::{self, CardSettings},
        engine::Engine,
    },
    dashboard::{self, auth},
    db::Database,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};

const CHAT: i64 = -1001;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const OTHER: i64 = 8;

/// OWNER is the bot's owner (GOUER_OWNER_USERS) in this test binary, and the
/// deployment has a dashboard.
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
    fn methods(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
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
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":1,"chat":{"id":body["chat_id"]}})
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
        Ok(json!({"message_id":777,"date":1,"chat":{"id":body["chat_id"],"type":"private"}}))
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
    for (id, first, username) in [
        (OWNER, "業主", ""),
        (MEMBER, "成員", "member_seven"),
        (OTHER, "另一位", ""),
    ] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(json!({"id":id,"first_name":first,"username":username}))?,
        )
        .await?;
    }
    // The owner reads Simplified Chinese.
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}

/// The page's server on a local port.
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
    async fn json(&self, path: &str) -> Result<(u16, Value)> {
        let response = self.get(path).await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
    /// A change, as the page sends it (its own header, a click's request id).
    async fn post(&self, path: &str, mut body: Value) -> Result<(u16, Value)> {
        body["request"] = json!(format!("web:{}", uuid::Uuid::new_v4()));
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .json(&body)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
    /// A file as the request's body (the artwork upload).
    async fn send(&self, path: &str, bytes: Vec<u8>) -> Result<(u16, Value)> {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .header("content-type", "image/png")
            .body(bytes)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.json().await.unwrap_or(Value::Null);
        Ok((status, body))
    }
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
async fn jobs(e: &Engine) -> Result<i64> {
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=?"))
            .bind(&e.tenant)
            .fetch_one(&e.db.pool)
            .await?,
    )
}
async fn card(e: &Engine) -> Result<CardSettings> {
    e.db.settings(&e.scope(CHAT), "card").await
}
fn ids(view: &Value) -> Vec<i64> {
    view["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["id"].as_i64().unwrap())
        .collect()
}
fn png(width: u32, height: u32) -> Result<Vec<u8>> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([9, 9, 9, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[tokio::test]
async fn callers_are_added_and_removed_in_one_edit_that_keeps_other_changes() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let path = format!("/api/g/{CHAT}/cards/callers");
    let (status, view) = owner.json(&path).await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["everyone_calls"], true);
    assert_eq!(view["max"], 100);
    assert!(ids(&view).is_empty());

    // An entry naming nobody the bot knows adds nobody (as in Telegram).
    let (status, refused) = owner
        .post(
            &format!("{path}/add"),
            json!({"text": format!("{MEMBER} @nobody_known")}),
        )
        .await?;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"], "invalid");
    assert_eq!(refused["unknown"], json!(["@nobody_known"]));
    assert!(card(&e).await?.trigger_users.is_empty());
    // Nothing typed, nothing listed: a hint.
    let (status, _) = owner
        .post(&format!("{path}/add"), json!({"text": " "}))
        .await?;
    assert_eq!(status, 400);

    // Meanwhile the card page changed another field (and an old key is kept).
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &json!({"listed_only": false, "scope": "ranked"}),
    )
    .await?;
    let (status, added) = owner
        .post(
            &format!("{path}/add"),
            json!({"text": format!("{MEMBER}，@member_seven、{OTHER}\n{OTHER}")}),
        )
        .await?;
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["added"], json!([MEMBER, OTHER]));
    assert_eq!(added["count"], 2);
    let stored = card(&e).await?;
    assert_eq!(stored.trigger_users, vec![MEMBER, OTHER]);
    assert!(!stored.listed_only, "the other change stays");
    assert_eq!(stored.rest["scope"], "ranked");
    let records = audits(&e, "card_trigger_users").await?;
    assert_eq!(
        records,
        vec![json!({"added":[MEMBER,OTHER],"count":2,"source":"web"})]
    );
    // Listed already: nobody new, the list as it was.
    let (status, again) = owner
        .post(&format!("{path}/add"), json!({"text": MEMBER.to_string()}))
        .await?;
    assert_eq!((status, again["added"].clone()), (200, json!([])));

    // The list as the page shows it: names and @usernames as last seen.
    let (_, view) = owner.json(&path).await?;
    assert_eq!(ids(&view), vec![MEMBER, OTHER]);
    assert_eq!(view["users"][0]["name"], "成員");
    assert_eq!(view["users"][0]["username"], "member_seven");
    assert_eq!(view["users"][1]["username"], Value::Null);

    // Removed, one or several.
    let (status, removed) = owner
        .post(&format!("{path}/remove"), json!({"users": [MEMBER]}))
        .await?;
    assert_eq!((status, removed["count"].clone()), (200, json!(1)));
    assert_eq!(card(&e).await?.trigger_users, vec![OTHER]);
    assert_eq!(
        audits(&e, "card_trigger_users").await?.last().unwrap(),
        &json!({"removed":MEMBER,"count":1,"source":"web"})
    );
    let (status, _) = owner
        .post(&format!("{path}/remove"), json!({"users": []}))
        .await?;
    assert_eq!(status, 400);
    Ok(())
}

#[tokio::test]
async fn only_whoever_may_operate_the_bot_reads_or_changes_the_cards() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let member = Browser::new(&e, &base, MEMBER).await?;
    for path in [
        format!("/api/g/{CHAT}/cards/callers"),
        format!("/api/g/{CHAT}/cards/vip"),
        format!("/api/g/{CHAT}/cards/regular"),
        format!("/api/g/{CHAT}/cards/art/glass"),
        format!("/api/g/{CHAT}/cards/preview"),
    ] {
        let response = member.get(&path).await?;
        assert_eq!(response.status().as_u16(), 403, "{path}");
    }
    let (status, refused) = member
        .post(
            &format!("/api/g/{CHAT}/cards/vip/apply"),
            json!({"text": format!("{MEMBER} 老闆")}),
        )
        .await?;
    assert_eq!(
        (status, refused["error"].clone()),
        (403, json!("forbidden"))
    );
    assert!(cards::title(&e.db, &e.scope(CHAT), MEMBER).await?.is_none());

    // A change only from the page itself (its own header).
    let owner = Browser::new(&e, &base, OWNER).await?;
    let response = owner
        .client
        .post(format!("{base}/api/g/{CHAT}/cards/callers/add"))
        .header("cookie", &owner.cookie)
        .json(&json!({"text": MEMBER.to_string()}))
        .send()
        .await?;
    assert_eq!(response.status().as_u16(), 403);
    assert!(card(&e).await?.trigger_users.is_empty());
    // Signed out.
    let response = reqwest::get(format!("{base}/api/g/{CHAT}/cards/vip")).await?;
    assert_eq!(response.status().as_u16(), 401);
    Ok(())
}

#[tokio::test]
async fn titles_apply_line_by_line_and_a_stale_list_removes_nobody() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let vip = format!("/api/g/{CHAT}/cards/vip");
    // On the 普通 list first: made VIP, they leave it.
    e.db.put_settings(&e.scope(CHAT), "card", &json!({"regular_users": [OTHER]}))
        .await?;
    let (status, report) = owner
        .post(
            &format!("{vip}/apply"),
            json!({"text": format!("{MEMBER} 老闆\n@nobody_known\n\n{OTHER}\n12345 -\n@long_title 這個頭銜實在太長了已經超過二十個字的上限了喔")}),
        )
        .await?;
    assert_eq!(status, 200, "{report}");
    let statuses: Vec<&str> = report["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["set", "failed", "premium", "untitled", "failed"]);
    assert_eq!(report["lines"][0]["user"], MEMBER);
    assert_eq!(report["lines"][0]["name"], "成員 @member_seven");
    assert_eq!(report["lines"][0]["title"], "老闆");
    assert_eq!(report["lines"][1]["number"], 2);
    assert_eq!(
        report["lines"][3]["number"], 4,
        "blank lines are not counted"
    );
    // The bot's own words, in the reader's language (zh-CN by default).
    assert!(
        report["lines"][1]["message"]
            .as_str()
            .unwrap()
            .contains("找不到这个用户名"),
        "{report}"
    );
    assert!(
        report["lines"][4]["message"]
            .as_str()
            .unwrap()
            .contains("20")
    );
    assert_eq!(
        report["counts"],
        json!({"premium":1,"set":1,"cleared":0,"failed":2})
    );
    assert_eq!(
        report["summary"],
        "已设为尊贵 1 人、设置头衔 1 笔、清除头衔 0 笔、失败 2 行"
    );
    assert!(card(&e).await?.regular_users.is_empty());
    assert_eq!(
        audits(&e, "card_title_set").await?,
        vec![json!({"target":MEMBER,"title":"老闆","previous":null,"source":"web"})]
    );
    assert_eq!(
        audits(&e, "card_premium_set").await?,
        vec![json!({"target":OTHER,"source":"web"})]
    );

    // The list, with each entry's revision.
    let (status, view) = owner.json(&vip).await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["count"], 2);
    let mut listed = ids(&view);
    listed.sort();
    assert_eq!(listed, vec![MEMBER, OTHER]);
    let entry = view["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == MEMBER)
        .unwrap()
        .clone();
    assert_eq!(entry["title"], "老闆");
    let revision = entry["revision"].as_i64().unwrap();

    // A list older than the entry removes nobody (409).
    let (status, stale) = owner
        .post(
            &format!("{vip}/remove"),
            json!({"members": [{"user": MEMBER, "revision": revision - 1}]}),
        )
        .await?;
    assert_eq!((status, stale["error"].clone()), (409, json!("stale")));
    assert!(cards::title(&e.db, &e.scope(CHAT), MEMBER).await?.is_some());
    // The current one makes them regular: off the list, onto the 普通 one.
    let (status, done) = owner
        .post(
            &format!("{vip}/remove"),
            json!({"members": [{"user": MEMBER, "revision": revision}]}),
        )
        .await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["done"], json!([MEMBER]));
    assert!(cards::title(&e.db, &e.scope(CHAT), MEMBER).await?.is_none());
    assert_eq!(card(&e).await?.regular_users, vec![MEMBER]);
    assert_eq!(
        audits(&e, "card_premium_removed").await?,
        vec![json!({"target":MEMBER,"title":"老闆","source":"web"})]
    );

    // Nothing typed; too many lines (the bot's words).
    let (status, _) = owner
        .post(&format!("{vip}/apply"), json!({"text": "\n \n"}))
        .await?;
    assert_eq!(status, 400);
    let many = (1..=51)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let (status, refused) = owner
        .post(&format!("{vip}/apply"), json!({"text": many}))
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["message"], "一次最多设置 50 行。");
    Ok(())
}

#[tokio::test]
async fn the_regular_list_takes_lines_and_members_leave_it_from_the_page() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let regular = format!("/api/g/{CHAT}/cards/regular");
    cards::set_title(&e.db, &e.scope(CHAT), OTHER, "老闆", OWNER, 1).await?;
    let (status, report) = owner
        .post(
            &format!("{regular}/apply"),
            json!({"text": format!("{MEMBER} 小明\n{OTHER}\n{MEMBER}")}),
        )
        .await?;
    assert_eq!(status, 200, "{report}");
    let lines = report["lines"].as_array().unwrap();
    assert_eq!(lines[0]["status"], "changed");
    assert_eq!(lines[0]["title"], "小明");
    assert_eq!(lines[0]["message"], "已设为普通，头衔：小明");
    assert_eq!(lines[1]["message"], "已设为普通（移出尊贵）");
    assert_eq!(lines[2]["status"], "unchanged");
    assert_eq!(report["counts"], json!({"moved":2,"retitled":1,"failed":0}));
    assert!(cards::title(&e.db, &e.scope(CHAT), OTHER).await?.is_none());
    let records = audits(&e, "card_regular_added").await?;
    assert_eq!(records[0]["added"], json!([MEMBER, OTHER]));
    assert_eq!(records[0]["source"], "web");

    // Newest first, with the 普通 title.
    let (status, view) = owner.json(&regular).await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(ids(&view), vec![OTHER, MEMBER]);
    assert_eq!(view["users"][1]["title"], "小明");
    assert_eq!(view["users"][0]["title"], Value::Null);
    assert_eq!(view["listed_only"], true);

    // Off the list (a member not on it is skipped); nobody on it: 409.
    let (status, done) = owner
        .post(
            &format!("{regular}/remove"),
            json!({"users": [MEMBER, 4242]}),
        )
        .await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        (done["done"].clone(), done["skipped"].clone()),
        (json!([MEMBER]), json!([4242]))
    );
    let stored = card(&e).await?;
    assert_eq!(stored.regular_users, vec![OTHER]);
    assert!(
        stored.regular_titles.is_empty(),
        "the title leaves with them"
    );
    let (status, _) = owner
        .post(&format!("{regular}/remove"), json!({"users": [4242]}))
        .await?;
    assert_eq!(status, 409);
    assert_eq!(
        audits(&e, "card_regular_removed").await?,
        vec![json!({"target":MEMBER,"source":"web"})]
    );
    Ok(())
}

#[tokio::test]
async fn artwork_is_uploaded_picked_from_the_gallery_and_removed_from_the_page() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let art = format!("/api/g/{CHAT}/cards/art/black_gold");
    let (status, view) = owner.json(&art).await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["background"]["set"], false);
    assert_eq!(view["background"]["source"]["kind"], "default");
    assert_eq!(view["size"], json!([1280, 650]));
    let gallery = view["gallery"].as_array().unwrap();
    assert!(gallery.len() > 1, "the built-in default and the presets");
    assert_eq!(gallery[0]["current"], true);
    assert_eq!(
        view["styles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == "black_gold")
            .unwrap()["vip"],
        true
    );
    // The gallery's pictures, for whoever is signed in.
    let picture = owner.get(gallery[1]["url"].as_str().unwrap()).await?;
    assert_eq!(picture.status().as_u16(), 200);
    assert_eq!(picture.headers()["content-type"], "image/jpeg");
    assert_eq!(
        owner
            .get("/api/p/cards/gallery/black_gold/99")
            .await?
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        owner
            .get("/api/p/cards/gallery/neon/0")
            .await?
            .status()
            .as_u16(),
        404
    );

    // An upload: the picture's own bytes, cut to the layout's canvas.
    let (status, view) = owner
        .send(&format!("{art}/file/background"), png(1400, 700)?)
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["background"]["set"], true);
    // It joins the shared gallery (1.1 補六十): the source is that entry.
    assert_eq!(view["background"]["source"]["kind"], "upload");
    let stored = cards::art(&e.db, &e.scope(CHAT), "black_gold")
        .await?
        .background
        .unwrap();
    assert_eq!(
        image::load_from_memory(&stored)?.to_rgb8().dimensions(),
        (1280, 650)
    );
    let file = owner
        .get(view["background"]["url"].as_str().unwrap())
        .await?;
    assert_eq!(file.status().as_u16(), 200);
    assert_eq!(file.bytes().await?.as_ref(), stored.as_slice());
    let records = audits(&e, "card_asset").await?;
    assert_eq!(records[0]["kind"], "background");
    assert_eq!(records[0]["source"], "web");
    // What is not a picture, too small, or too large: the bot's words.
    let (status, refused) = owner
        .send(&format!("{art}/file/overlay"), b"not a picture".to_vec())
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["message"], "图片无法解析，请使用 PNG 或 JPEG。");
    let (status, _) = owner
        .send(&format!("{art}/file/overlay"), png(10, 10)?)
        .await?;
    assert_eq!(status, 400);
    let (status, refused) = owner
        .send(&format!("{art}/file/overlay"), vec![0; 2 * 1024 * 1024 + 1])
        .await?;
    assert_eq!(status, 413, "{refused}");
    let (status, _) = owner
        .send(&format!("{art}/file/sticker"), png(1400, 700)?)
        .await?;
    assert_eq!(status, 400);
    assert!(
        cards::art(&e.db, &e.scope(CHAT), "black_gold")
            .await?
            .overlay
            .is_none()
    );

    // A gallery pick for the whole group.
    let (status, view) = owner
        .post(&format!("{art}/preset"), json!({"index": 2}))
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["background"]["source"]["kind"], "preset");
    assert_eq!(view["background"]["source"]["index"], 2);
    assert_eq!(view["gallery"][2]["current"], true);
    assert!(view["applied"].as_str().is_some());
    let picked = audits(&e, "card_art_preset").await?;
    assert_eq!(picked[0]["source"], "web");
    let (status, _) = owner
        .post(&format!("{art}/preset"), json!({"index": 99}))
        .await?;
    assert_eq!(status, 404);

    // Removed: the built-in background again.
    let (status, view) = owner
        .post(&format!("{art}/remove"), json!({"kind": "background"}))
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["background"]["source"]["kind"], "default");
    assert!(
        cards::art(&e.db, &e.scope(CHAT), "black_gold")
            .await?
            .background
            .is_none()
    );
    assert_eq!(
        audits(&e, "card_asset_removed").await?,
        vec![json!({"style":"black_gold","kind":"background","source":"web"})]
    );
    let (status, refused) = owner.json(&format!("/api/g/{CHAT}/cards/art/neon")).await?;
    assert_eq!(status, 400, "{refused}");
    Ok(())
}

#[tokio::test]
async fn a_preview_is_drawn_for_the_page_and_nothing_is_queued_or_sent() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let preview = format!("/api/g/{CHAT}/cards/preview");
    let before = jobs(&e).await?;
    for query in [
        "",
        "?vip=true",
        "?vip=true&style=terminal",
        "?style=gold_ring",
    ] {
        let response = owner.get(&format!("{preview}{query}")).await?;
        assert_eq!(response.status().as_u16(), 200, "{query}");
        assert_eq!(response.headers()["content-type"], "image/jpeg");
        assert_eq!(response.headers()["cache-control"], "no-store");
        let bytes = response.bytes().await?;
        assert_eq!(&bytes[..2], [0xFF, 0xD8], "{query}");
    }
    let terminal = owner
        .get(&format!("{preview}?vip=true&style=terminal"))
        .await?
        .bytes()
        .await?;
    assert_eq!(
        image::load_from_memory(&terminal)?.to_rgb8().dimensions(),
        gouer::content::card::Style::Terminal.size()
    );
    // A member on one of the lists; anyone else is not drawn.
    let (status, refused) = owner.json(&format!("{preview}?member={MEMBER}")).await?;
    assert_eq!((status, refused["error"].clone()), (404, json!("missing")));
    cards::set_title(&e.db, &e.scope(CHAT), MEMBER, "老闆", OWNER, 1).await?;
    let response = owner.get(&format!("{preview}?member={MEMBER}")).await?;
    assert_eq!(response.status().as_u16(), 200);
    let (status, _) = owner.json(&format!("{preview}?style=neon")).await?;
    assert_eq!(status, 400);
    // Nothing queued, nothing sent to Telegram.
    assert_eq!(jobs(&e).await?, before);
    assert!(
        !api.methods()
            .iter()
            .any(|m| m.starts_with("send") || m.starts_with("edit")),
        "{:?}",
        api.methods()
    );
    Ok(())
}

#[tokio::test]
async fn uploads_join_the_shared_gallery_and_are_picked_or_deleted_from_the_page() -> Result<()> {
    // 1.1 補六十 (10-27): an upload from the page joins the layout's gallery
    // of every group; another group picks it by id; deleting it takes it out
    // of every gallery while the groups using it keep it.
    let (e, _) = setup().await?;
    const SECOND: i64 = -1002;
    e.bind(SECOND, OWNER).await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let art = |chat: i64| format!("/api/g/{chat}/cards/art/black_gold");
    let presets = gouer::content::card::presets(gouer::content::card::Style::BlackGold).len();
    let (status, view) = owner
        .send(&format!("{}/file/background", art(CHAT)), png(1400, 700)?)
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["uploads_max"], cards::GALLERY_UPLOADS);
    let gallery = view["gallery"].as_array().unwrap();
    assert_eq!(gallery.len(), presets + 2);
    let tile = gallery[presets + 1].clone();
    assert_eq!(tile["index"], presets + 1);
    assert_eq!(tile["current"], true);
    // OWNER uploaded it (and is the bot's owner here): theirs to delete.
    assert_eq!(tile["removable"], true);
    // Named in the reader's words and time.
    assert!(
        tile["name"].as_str().unwrap().starts_with("自定义 "),
        "{tile}"
    );
    assert_eq!(view["background"]["source"]["kind"], "upload");
    assert_eq!(view["background"]["source"]["index"], presets + 1);
    let id = tile["upload"].as_str().unwrap().to_owned();
    let stored = cards::art(&e.db, &e.scope(CHAT), "black_gold")
        .await?
        .background
        .unwrap();
    assert_eq!(id, cards::upload_id(&stored));
    let url = tile["url"].as_str().unwrap().to_owned();
    let file = owner.get(&url).await?;
    assert_eq!(file.status().as_u16(), 200);
    assert_eq!(file.headers()["content-type"], "image/jpeg");
    assert_eq!(file.bytes().await?.as_ref(), stored.as_slice());

    // The second group's gallery has it; a pick there applies it.
    let (status, view) = owner.json(&art(SECOND)).await?;
    assert_eq!(status, 200, "{view}");
    let there = view["gallery"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["upload"] == json!(id))
        .cloned()
        .unwrap();
    assert_eq!(there["current"], false);
    let (status, view) = owner
        .post(&format!("{}/preset", art(SECOND)), json!({"upload": id}))
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["background"]["source"]["kind"], "upload");
    assert_eq!(view["applied"], there["name"]);
    assert_eq!(
        cards::art(&e.db, &e.scope(SECOND), "black_gold")
            .await?
            .background,
        Some(stored.clone())
    );
    assert_eq!(
        audits(&e, "card_art_preset").await?,
        vec![json!({"style":"black_gold","preset":format!("upload:{id}"),"source":"web"})]
    );
    let (status, _) = owner
        .post(
            &format!("{}/preset", art(SECOND)),
            json!({"upload": "not-an-id"}),
        )
        .await?;
    assert_eq!(status, 400);

    // Deleted from the page: gone from every gallery, kept by both groups.
    let (status, view) = owner
        .post(&format!("{}/upload/{id}/remove", art(SECOND)), json!({}))
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["removed"], true);
    assert_eq!(view["gallery"].as_array().unwrap().len(), presets + 1);
    assert_eq!(view["background"]["source"]["kind"], "custom");
    for chat in [CHAT, SECOND] {
        assert_eq!(
            cards::art(&e.db, &e.scope(chat), "black_gold")
                .await?
                .background,
            Some(stored.clone())
        );
    }
    assert_eq!(
        audits(&e, "card_gallery_removed").await?,
        vec![json!({"style":"black_gold","id":id,"uploaded_by":OWNER,"source":"web"})]
    );
    assert_eq!(owner.get(&url).await?.status().as_u16(), 404);
    let (status, _) = owner
        .post(&format!("{}/preset", art(SECOND)), json!({"upload": id}))
        .await?;
    assert!(status >= 400, "{status}");
    let (status, view) = owner
        .post(&format!("{}/upload/{id}/remove", art(SECOND)), json!({}))
        .await?;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["removed"], false);
    Ok(())
}
