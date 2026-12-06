//! A8 stage two, part two: the reference bot's scheduled-post page (定時消息 →
//! 消息 N) with send now, delete previous, pin, sending hours and dates.
use anyhow::Result;
use async_trait::async_trait;
use chrono::TimeZone;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor::{error_text, parse_day, parse_window},
        engine::Engine,
    },
    content::{library, schedule::Announcement},
    db::Database,
    model::{Effect, Update},
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const BOT: i64 = 99;

struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
    bot_can_pin: AtomicBool,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            sequence: AtomicI64::new(900),
            bot_can_pin: AtomicBool::new(true),
        }
    }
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
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_pin_messages":self.bot_can_pin.load(Ordering::SeqCst)}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "sendMessage" | "sendPhoto" => json!({
                "message_id": self.sequence.fetch_add(1, Ordering::SeqCst),
                "date": AT,
                "chat": {"id": body["chat_id"]}
            }),
            _ => json!(true),
        })
    }
    async fn upload(
        &self,
        method: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.call(method, body).await
    }
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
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
    e.db.set_preferences(&e.tenant, OWNER, "zh-TW", "Asia/Taipei")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
fn say(id: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":OWNER,"first_name":"O"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
/// The menu the user ends up looking at.
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .rev()
        .find(|x| {
            x.body.get("reply_markup").is_some()
                && matches!(x.method.as_str(), "sendMessage" | "editMessageText")
        })
        .expect("a menu")
}
fn text(effects: &[Effect]) -> String {
    screen(effects).body["text"].as_str().unwrap().to_owned()
}
fn labels(effects: &[Effect]) -> Vec<Vec<String>> {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|b| b["text"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}
/// The callback of the button whose label is `label`.
fn press(effects: &[Effect], label: &str) -> String {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter())
        .find(|b| b["text"] == label)
        .unwrap_or_else(|| panic!("no button {label}: {:?}", labels(effects)))["callback_data"]
        .as_str()
        .unwrap()
        .to_owned()
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
fn taipei(day: u32, hour: u32, minute: u32) -> i64 {
    chrono_tz::Asia::Taipei
        .with_ymd_and_hms(2027, 1, day, hour, minute, 0)
        .unwrap()
        .timestamp()
}

#[tokio::test]
async fn post_list_and_page_follow_the_reference_layout() -> Result<()> {
    let (e, _) = setup().await?;
    // 新增 adds a numbered row and stays on the list (reference behaviour).
    let list = e.handle(&click(1, &format!("new:ann:{CHAT}")), AT).await?;
    let shown = text(&list);
    assert!(shown.contains("⏱ <b>定時消息</b>"), "{shown}");
    assert!(shown.contains("設定 <b>測試群</b> 每隔幾分鐘/小時重複發送的消息"));
    assert!(shown.contains("消息 1 名稱:-\n ├狀態: ❌ 關閉\n ├1 小時 發送一次\n ├媒體圖片: ❌\n ├連結按鈕: ❌\n └文本內容: ❌"), "{shown}");
    assert_eq!(labels(&list)[0], ["💬 消息1", "❌ 關閉", "🗑 刪除"]);
    // 批量工具 (09-28) sits locked beside 新增 until the chat switches it on.
    assert_eq!(labels(&list)[1], ["⊕ 新增", "🔒 批量建立"]);
    assert_eq!(labels(&list)[2], ["« 返回"]);
    let list = e.handle(&click(2, &press(&list, "⊕ 新增")), AT).await?;
    assert_eq!(labels(&list)[1], ["💬 消息2", "❌ 關閉", "🗑 刪除"]);
    assert!(text(&list).contains("└文本內容: ❌\n\n消息 2 名稱:-"));
    // One post's page, row by row as recorded from the reference bot.
    let page = e.handle(&click(3, &press(&list, "💬 消息1")), AT).await?;
    let shown = text(&page);
    for line in [
        "透過此選單，你可以配置消息的發送參數",
        "🏷 名稱: -",
        "🔴 狀態: ❌ 關閉",
        "🔁 重複間隔: 1 小時",
        "🕘 時段: -",
        "📅 開始日期: -",
        "📅 結束日期: -",
        "🖼 媒體圖片: ❌",
        "🔗 連結按鈕: ❌",
        "📝 文本內容: ❌",
    ] {
        assert!(shown.contains(line), "{line} in {shown}");
    }
    assert_eq!(
        labels(&page),
        vec![
            vec!["✏️ 編輯消息名稱"],
            vec!["⚡立即發送"],
            vec!["狀態:", "開啟", "✅ 關閉"],
            vec!["刪除上一條", "是", "✅ 否"],
            vec!["📌 置頂:", "是", "✅ 否"],
            vec!["📝 修改文本", "📷 修改媒體"],
            vec!["🔘 修改按鈕", "👁 預覽消息"],
            vec!["🔁 間隔時間", "🕘 設定時段"],
            vec!["📅 開始日期", "📅 結束日期"],
            vec!["« 返回"],
        ]
    );
    assert_eq!(press(&page, "« 返回"), format!("lib:ann:{CHAT}:0"));
    // Switching on an empty post is refused with a readable reason.
    let refused = e
        .handle(&click(4, &press(&page, "開啟")), AT)
        .await
        .unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-TW").as_deref(),
        Some("請先設定文字或媒體。")
    );
    Ok(())
}

#[tokio::test]
async fn text_and_media_are_edited_separately() -> Result<()> {
    let (e, _) = setup().await?;
    let record = library::create(&e.db, &e.scope(CHAT), "ann", OWNER, "split", AT).await?;
    let page = e
        .handle(&click(1, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    let prompt = e
        .handle(&click(2, &press(&page, "📝 修改文本")), AT)
        .await?;
    assert!(text(&prompt).contains("修改媒體"));
    let page = e
        .handle(
            &say(
                3,
                json!({"text":"Hello team","entities":[{"type":"bold","offset":0,"length":5}]}),
            ),
            AT,
        )
        .await?;
    assert!(text(&page).contains("📝 文本內容: ✅"));
    assert!(text(&page).contains("🖼 媒體圖片: ❌"));
    // A photo without a caption keeps the text; the media is the largest size.
    e.handle(&click(4, &press(&page, "📷 修改媒體")), AT)
        .await?;
    let photo = json!([{"file_id":"small","width":90,"height":90},{"file_id":"large","width":900,"height":900}]);
    let page = e.handle(&say(5, json!({"photo":photo})), AT).await?;
    let content = &library::get(&e.db, &e.tenant, &record.id).await?.body["content"];
    assert_eq!(content["file_id"], "large");
    assert_eq!(content["media_kind"], "photo");
    assert_eq!(content["text"], "Hello team");
    assert_eq!(content["entities"][0]["type"], "bold");
    assert!(text(&page).contains("🖼 媒體圖片: ✅"));
    // With a caption, the caption becomes the text as well.
    e.handle(&click(6, &press(&page, "📷 修改媒體")), AT)
        .await?;
    let page = e
        .handle(&say(7, json!({"photo":photo,"caption":"New caption"})), AT)
        .await?;
    assert_eq!(
        library::get(&e.db, &e.tenant, &record.id).await?.body["content"]["text"],
        "New caption"
    );
    // Text editing refuses media; `-` removes the media again.
    e.handle(&click(8, &press(&page, "📝 修改文本")), AT)
        .await?;
    let refused = e
        .handle(&say(9, json!({"photo":photo})), AT)
        .await
        .unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-TW").as_deref(),
        Some("請傳送文字；圖片或影片請用「修改媒體」。")
    );
    let page = e
        .handle(&click(10, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    e.handle(&click(11, &press(&page, "📷 修改媒體")), AT)
        .await?;
    e.handle(&say(12, json!({"text":"-"})), AT).await?;
    let content = &library::get(&e.db, &e.tenant, &record.id).await?.body["content"];
    assert!(content["file_id"].is_null());
    assert_eq!(content["text"], "New caption");
    Ok(())
}

#[tokio::test]
async fn send_now_deletes_the_previous_post_and_pins_quietly() -> Result<()> {
    let (e, api) = setup().await?;
    let record = library::create(&e.db, &e.scope(CHAT), "ann", OWNER, "now", AT).await?;
    let mut body = record.body.clone();
    body["content"] = json!({"text":"Scheduled"});
    library::save(&e.db, &record, body, "draft", OWNER, AT).await?;
    let page = e
        .handle(&click(1, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    let row = |effects: &[Effect], index: usize| labels(effects)[index].clone();
    // Deleting the previous post and pinning are two yes/no rows.
    let page = e
        .handle(&click(2, &press(&page, "是")), AT) // first 是: 刪除上一條
        .await?;
    assert_eq!(row(&page, 3), ["刪除上一條", "✅ 是", "否"]);
    // 10-03: with it on, how long the one before stays is offered below.
    assert_eq!(row(&page, 4), ["⏳ 延後刪除上一條: 立即"]);
    let pin_yes = screen(&page).body["reply_markup"]["inline_keyboard"][5][1]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    // Without the bot's pin right, pinning cannot be switched on.
    api.bot_can_pin.store(false, Ordering::SeqCst);
    let refused = e.handle(&click(3, &pin_yes), AT).await.unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-TW").as_deref(),
        Some("機器人需要「置頂訊息」管理權限，才能開啟置頂。")
    );
    api.bot_can_pin.store(true, Ordering::SeqCst);
    let page = e.handle(&click(4, &pin_yes), AT).await?;
    assert_eq!(row(&page, 5), ["📌 置頂:", "✅ 是", "否"]);
    // ⚡立即發送 works while the post is off and leaves the schedule alone.
    let send = press(&page, "⚡立即發送");
    let effects = e.handle(&click(5, &send), AT).await?;
    assert!(
        effects[0].body["text"]
            .as_str()
            .unwrap()
            .contains("已排入發送")
    );
    pump(&e, AT).await?;
    let effects = e.handle(&click(6, &send), AT).await?;
    // The same click delivered twice queues one post.
    e.handle(&click(6, &send), AT).await?;
    drop(effects);
    pump(&e, AT).await?;
    let posts: Vec<Value> = api
        .called("sendMessage")
        .into_iter()
        .filter(|b| b["text"] == "Scheduled")
        .collect();
    assert_eq!(posts.len(), 2, "{:?}", api.calls.lock().unwrap());
    assert!(posts.iter().all(|b| b["chat_id"] == CHAT));
    // Posts never notify every member (09-26).
    assert!(posts.iter().all(|b| b["disable_notification"] == true));
    let pins = api.called("pinChatMessage");
    assert_eq!(pins.len(), 2);
    assert!(pins.iter().all(|b| b["disable_notification"] == true));
    // The first post (900) goes when the second (901) is delivered.
    assert!(
        api.called("deleteMessages")
            .iter()
            .any(|b| b["message_ids"] == json!([900]))
    );
    let saved = library::get(&e.db, &e.tenant, &record.id).await?;
    assert_eq!(saved.state, "draft");
    assert_eq!(saved.next_due, 0);
    Ok(())
}

/// 10-03 業主: 刪除上一條 can wait. The time is picked by buttons (set
/// times, then finer steps), and the post before stays that long after the
/// new one lands.
#[tokio::test]
async fn the_previous_post_can_stay_a_while_after_the_next_one() -> Result<()> {
    let (e, api) = setup().await?;
    let record = library::create(&e.db, &e.scope(CHAT), "ann", OWNER, "later", AT).await?;
    let mut body = record.body.clone();
    body["content"] = json!({"text":"Scheduled"});
    library::save(&e.db, &record, body, "draft", OWNER, AT).await?;
    let page = e
        .handle(&click(1, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    // Off: no delay is offered.
    assert!(
        !labels(&page)
            .concat()
            .iter()
            .any(|l| l.contains("延後刪除"))
    );
    let page = e.handle(&click(2, &press(&page, "是")), AT).await?;
    let delay = e
        .handle(&click(3, &press(&page, "⏳ 延後刪除上一條: 立即")), AT)
        .await?;
    assert_eq!(
        labels(&delay),
        [
            vec!["✅ 立即", "1 分鐘", "5 分鐘"],
            vec!["10 分鐘", "30 分鐘", "1 小時"],
            vec!["3 小時", "6 小時", "12 小時"],
            vec!["1 天"],
            vec!["−10 分鐘", "−1 分鐘", "+1 分鐘", "+10 分鐘"],
            vec!["−1 小時", "+1 小時"],
            vec!["« 返回"],
        ]
    );
    // A set time, then finer steps; never below none nor past a day.
    let delay = e.handle(&click(4, &press(&delay, "10 分鐘")), AT).await?;
    assert!(text(&delay).contains("目前: 10 分鐘"), "{}", text(&delay));
    let delay = e.handle(&click(5, &press(&delay, "+1 小時")), AT).await?;
    assert!(text(&delay).contains("目前: 1 小時 10 分鐘"));
    let delay = e.handle(&click(6, &press(&delay, "−1 小時")), AT).await?;
    let delay = e.handle(&click(7, &press(&delay, "−1 分鐘")), AT).await?;
    assert!(text(&delay).contains("目前: 9 分鐘"));
    let least = e.handle(&click(8, &press(&delay, "−10 分鐘")), AT).await?;
    assert!(text(&least).contains("目前: 立即"));
    let most = e.handle(&click(9, &press(&least, "1 天")), AT).await?;
    let most = e.handle(&click(10, &press(&most, "+10 分鐘")), AT).await?;
    assert!(text(&most).contains("目前: 1 天"));
    let delay = e.handle(&click(11, &press(&most, "5 分鐘")), AT).await?;
    let saved = library::get(&e.db, &e.tenant, &record.id).await?;
    assert_eq!(saved.body["delete_previous_delay"], 300);
    let page = e.handle(&click(12, &press(&delay, "« 返回")), AT).await?;
    let send = press(&page, "⚡立即發送");
    assert!(labels(&page).contains(&vec!["⏳ 延後刪除上一條: 5 分鐘".to_owned()]));
    // Two posts: the first stays until five minutes after the second.
    e.handle(&click(13, &send), AT).await?;
    pump(&e, AT).await?;
    e.handle(&click(14, &send), AT + 60).await?;
    pump(&e, AT + 60).await?;
    pump(&e, AT + 60 + 299).await?;
    assert!(api.called("deleteMessages").is_empty());
    pump(&e, AT + 60 + 300).await?;
    assert_eq!(
        api.called("deleteMessages")
            .iter()
            .map(|b| b["message_ids"].clone())
            .collect::<Vec<_>>(),
        [json!([900])]
    );
    Ok(())
}

#[tokio::test]
async fn interval_hours_and_dates_are_set_from_the_page() -> Result<()> {
    let (e, _) = setup().await?;
    let record = library::create(&e.db, &e.scope(CHAT), "ann", OWNER, "hours", AT).await?;
    let page = e
        .handle(&click(1, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    let presets = e
        .handle(&click(2, &press(&page, "🔁 間隔時間")), AT)
        .await?;
    assert_eq!(labels(&presets)[0], ["10 分鐘", "30 分鐘", "✅ 1 小時"]);
    let page = e.handle(&click(3, &press(&presets, "2 小時")), AT).await?;
    assert!(text(&page).contains("🔁 重複間隔: 2 小時"));
    let prompt = e
        .handle(&click(4, &press(&page, "🕘 設定時段")), AT)
        .await?;
    assert_eq!(labels(&prompt)[0], ["全天發送"]);
    let page = e.handle(&say(5, json!({"text":"09:00-22:00"})), AT).await?;
    assert!(
        text(&page).contains("🕘 時段: 09:00-22:00"),
        "{}",
        text(&page)
    );
    let prompt = e
        .handle(&click(6, &press(&page, "🕘 設定時段")), AT)
        .await?;
    let page = e.handle(&click(7, &press(&prompt, "全天發送")), AT).await?;
    assert!(text(&page).contains("🕘 時段: -"));
    e.handle(&click(8, &press(&page, "📅 開始日期")), AT)
        .await?;
    let page = e.handle(&say(9, json!({"text":"2027-02-01"})), AT).await?;
    assert!(text(&page).contains("📅 開始日期: 2027-02-01"));
    e.handle(&click(10, &press(&page, "📅 結束日期")), AT)
        .await?;
    let refused = e
        .handle(&say(11, json!({"text":"2027-01-31"})), AT)
        .await
        .unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-TW").as_deref(),
        Some("結束日期不能早於開始日期。")
    );
    let page = e.handle(&say(12, json!({"text":"2027-02-28"})), AT).await?;
    assert!(text(&page).contains("📅 結束日期: 2027-02-28"));
    // Switched on, the first send waits for the start date.
    let mut body = library::get(&e.db, &e.tenant, &record.id).await?.body;
    body["content"] = json!({"text":"From February"});
    let current = library::get(&e.db, &e.tenant, &record.id).await?;
    library::save(&e.db, &current, body, "draft", OWNER, AT).await?;
    let page = e
        .handle(&click(13, &format!("ed:{}:0:view", record.id)), AT)
        .await?;
    let page = e.handle(&click(14, &press(&page, "開啟")), AT).await?;
    assert!(text(&page).contains("🔴 狀態: ✅ 開啟"));
    let saved = library::get(&e.db, &e.tenant, &record.id).await?;
    assert!(
        saved.next_due >= taipei(1, 0, 0) + 31 * 86_400,
        "{}",
        saved.next_due
    );
    Ok(())
}

#[test]
fn hours_and_dates_bound_the_next_send() -> Result<()> {
    let window = parse_window("09:00-12:00", "Asia/Taipei")?;
    assert_eq!((window.start, window.end), (540, 720));
    let night = parse_window("22:00～02:00 UTC", "Asia/Taipei")?;
    assert_eq!(
        (night.start, night.end, night.timezone.as_str()),
        (1320, 120, "UTC")
    );
    assert!(parse_window("09:00-09:00", "Asia/Taipei").is_err());
    assert!(parse_window("九點到十點", "Asia/Taipei").is_err());
    assert_eq!(
        parse_day("2027-01-20", "Asia/Taipei", false)?,
        taipei(20, 0, 0)
    );
    assert_eq!(
        parse_day("2027-01-20", "Asia/Taipei", true)?,
        taipei(21, 0, 0) - 1
    );
    let post = |window: Option<Value>, starts_at: i64, ends_at: i64| -> Announcement {
        serde_json::from_value(json!({
            "id":"x","enabled":true,"content":{"text":"t"},
            "schedule":{"kind":"interval","seconds":3600,"origin":taipei(15, 0, 0)},
            "window":window,"starts_at":starts_at,"ends_at":ends_at
        }))
        .unwrap()
    };
    let hours = json!({"start":540,"end":720,"timezone":"Asia/Taipei"});
    // Inside the hours: the next hourly slot; the end is included (12:00).
    assert_eq!(
        post(Some(hours.clone()), 0, 0).next_after(taipei(15, 10, 30))?,
        Some(taipei(15, 11, 0))
    );
    assert_eq!(
        post(Some(hours.clone()), 0, 0).next_after(taipei(15, 11, 30))?,
        Some(taipei(15, 12, 0))
    );
    // After the hours: the next morning.
    assert_eq!(
        post(Some(hours.clone()), 0, 0).next_after(taipei(15, 12, 30))?,
        Some(taipei(16, 9, 0))
    );
    // Across midnight.
    let late = json!({"start":1320,"end":60,"timezone":"Asia/Taipei"});
    assert_eq!(
        post(Some(late), 0, 0).next_after(taipei(15, 1, 30))?,
        Some(taipei(15, 22, 0))
    );
    // A start date moves the first send; an end date stops the schedule.
    assert_eq!(
        post(Some(hours.clone()), taipei(20, 0, 0), 0).next_after(taipei(15, 10, 30))?,
        Some(taipei(20, 9, 0))
    );
    assert_eq!(
        post(None, 0, taipei(15, 23, 59)).next_after(taipei(15, 23, 30))?,
        None
    );
    // Hours that no hourly slot ever reaches: no send at all.
    let narrow = json!({"start":545,"end":550,"timezone":"Asia/Taipei"});
    assert_eq!(
        post(Some(narrow), 0, 0).next_after(taipei(15, 10, 0))?,
        None
    );
    Ok(())
}

#[tokio::test]
async fn a_post_missed_past_its_hours_is_skipped_not_sent_at_night() -> Result<()> {
    let (e, api) = setup().await?;
    let record = library::create(
        &e.db,
        &e.scope(CHAT),
        "ann",
        OWNER,
        "late",
        taipei(15, 10, 30),
    )
    .await?;
    let mut body = record.body.clone();
    body["content"] = json!({"text":"Morning"});
    body["schedule"] = json!({"kind":"interval","seconds":3600,"origin":taipei(15, 0, 0)});
    body["window"] = json!({"start":540,"end":720,"timezone":"Asia/Taipei"});
    let record = library::save(&e.db, &record, body, "active", OWNER, taipei(15, 10, 30)).await?;
    assert_eq!(record.next_due, taipei(15, 11, 0));
    // On time (30 seconds late): sent.
    schedule_once(&e, taipei(15, 11, 0) + 30).await?;
    pump(&e, taipei(15, 11, 0) + 30).await?;
    assert_eq!(api.called("sendMessage").len(), 1);
    assert_eq!(
        library::get(&e.db, &e.tenant, &record.id).await?.next_due,
        taipei(15, 12, 0)
    );
    // Back two hours after the 12:00 slot: outside the hours, so it is dropped
    // and the schedule moves on to the next morning.
    schedule_once(&e, taipei(15, 14, 0)).await?;
    pump(&e, taipei(15, 14, 0)).await?;
    assert_eq!(api.called("sendMessage").len(), 1);
    assert_eq!(
        library::get(&e.db, &e.tenant, &record.id).await?.next_due,
        taipei(16, 9, 0)
    );
    Ok(())
}
