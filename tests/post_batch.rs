//! 定時消息批量工具 (09-28 owner call): 批量建立 from consecutive messages,
//! 批次修改 of the ticked posts and 套用到其他群組, off in each chat until
//! switched on; whatever is made or copied starts switched off. The user's
//! 09-28 review left out 複製到多個時間.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor::{error_text, parse_day},
        engine::Engine,
        groupcmds,
        postbatch::split_blocks,
    },
    content::{
        library::{self, Record},
        schedule::{Announcement, Schedule},
    },
    db::Database,
    model::{Effect, Update},
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};

/// Long ids, so the callbacks measured are the longest they get.
const CHAT: i64 = -1001234567890;
/// Another group OWNER owns.
const OTHER: i64 = -1009876543210;
/// A group where OWNER is only a member.
const THIRD: i64 = -1005555555555;
/// A channel where OWNER may not post.
const CHANNEL: i64 = -1007777777777;
/// One more group OWNER owns.
const FOURTH: i64 = -1008888888888;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const BOT: i64 = 99;

struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
    bot_can_pin: AtomicBool,
    other_revoked: AtomicBool,
    other_no_pin: AtomicBool,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            sequence: AtomicI64::new(900),
            bot_can_pin: AtomicBool::new(true),
            other_revoked: AtomicBool::new(false),
            other_no_pin: AtomicBool::new(false),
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
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_post_messages":true,"can_edit_messages":true,
                    "can_pin_messages":self.bot_can_pin.load(Ordering::SeqCst)
                        && !(chat == OTHER && self.other_no_pin.load(Ordering::SeqCst))}),
                Some(OWNER) if chat == THIRD => {
                    json!({"status":"member","user":{"id":OWNER}})
                }
                Some(OWNER) if chat == CHANNEL => {
                    json!({"status":"administrator","user":{"id":OWNER},"can_post_messages":false})
                }
                Some(OWNER) if chat == OTHER && self.other_revoked.load(Ordering::SeqCst) => {
                    json!({"status":"member","user":{"id":OWNER}})
                }
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":chat,
            "type":if chat == CHANNEL {"channel"} else {"supergroup"},
            "title":match chat {
                CHAT => "甲群",
                OTHER => "乙群",
                THIRD => "丙群",
                CHANNEL => "丁頻道",
                _ => "戊群",
            }}),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "sendMessage" | "sendPhoto" => json!({
                "message_id": self.sequence.fetch_add(1, Ordering::SeqCst),
                "date": AT,
                "chat": {"id": chat}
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
fn engine(db: Database, api: Arc<Api>, tenant: String, access: Access) -> Engine {
    Engine {
        db,
        api,
        tenant,
        bot_id: BOT,
        username: "test_bot".into(),
        access,
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    }
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let e = engine(
        db,
        api.clone(),
        uuid::Uuid::new_v4().simple().to_string(),
        Access::all(),
    );
    e.bind(CHAT, OWNER).await?;
    e.bind(OTHER, OWNER).await?;
    // Chats the bot works in where OWNER may not copy to.
    for (chat, kind, title) in [
        (THIRD, "supergroup", "丙群"),
        (CHANNEL, "channel", "丁頻道"),
    ] {
        sqlx::query(
            &e.db
                .sql("INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,?,?,1)"),
        )
        .bind(&e.tenant)
        .bind(chat)
        .bind(kind)
        .bind(title)
        .execute(&e.db.pool)
        .await?;
    }
    e.db.set_preferences(&e.tenant, OWNER, "zh-TW", "Asia/Taipei")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn click_as(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
fn click(id: i64, data: &str) -> Update {
    click_as(id, OWNER, data)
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
fn cells(effects: &[Effect]) -> Vec<Value> {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().clone())
        .collect()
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
fn callbacks(effects: &[Effect]) -> Vec<String> {
    cells(effects)
        .iter()
        .map(|b| b["callback_data"].as_str().unwrap().to_owned())
        .collect()
}
/// The callback of the button whose label is `label`.
fn press(effects: &[Effect], label: &str) -> String {
    cells(effects)
        .iter()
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
async fn enable(e: &Engine) -> Result<()> {
    e.handle(&click(900, &format!("pb:{CHAT}:sw:1")), AT)
        .await?;
    Ok(())
}
/// A post with this text (and the given extra fields), switched off; posts
/// made one after another are 消息 1, 2, 3… in that order.
async fn post(e: &Engine, chat: i64, request: &str, text: &str, extra: Value) -> Result<Record> {
    let record = library::create(&e.db, &e.scope(chat), "ann", OWNER, request, AT).await?;
    let made: i64 =
        sqlx::query_scalar(&e.db.sql(
            "SELECT COUNT(*) FROM content_library WHERE tenant=? AND chat_id=? AND kind='ann'",
        ))
        .bind(&e.tenant)
        .bind(chat)
        .fetch_one(&e.db.pool)
        .await?;
    sqlx::query(
        &e.db
            .sql("UPDATE content_library SET created_at=? WHERE tenant=? AND id=?"),
    )
    .bind(AT - 1000 + made)
    .bind(&e.tenant)
    .bind(&record.id)
    .execute(&e.db.pool)
    .await?;
    let mut body = record.body.clone();
    if !text.is_empty() {
        body["content"] = json!({"text":text});
    }
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    library::save(&e.db, &record, body, "draft", OWNER, AT).await
}
async fn posts(e: &Engine, chat: i64) -> Result<Vec<Record>> {
    library::list_posts(&e.db, &e.scope(chat)).await
}
fn item(record: &Record) -> Announcement {
    serde_json::from_value(record.body.clone()).unwrap()
}
async fn audits(e: &Engine, chat: i64, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND chat_id=? AND action=? ORDER BY created_at",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
fn refused(error: anyhow::Error) -> String {
    error_text(&error, "zh-TW").unwrap_or_else(|| error.to_string())
}

#[tokio::test]
async fn batch_tools_stay_locked_until_switched_on() -> Result<()> {
    let (e, _) = setup().await?;
    let list = e.handle(&click(1, &format!("new:ann:{CHAT}")), AT).await?;
    assert_eq!(labels(&list)[1], ["⊕ 新增", "🔒 批量建立"]);
    assert_eq!(labels(&list).len(), 3);
    let page = e.handle(&click(2, &press(&list, "💬 消息1")), AT).await?;
    let before = labels(&page);
    assert_eq!(before.last().unwrap(), &["« 返回"]);
    assert!(!before.iter().flatten().any(|l| l.contains("套用")));
    // 🔒 explains the tools and offers to switch them on; nothing else works.
    let lock = e
        .handle(&click(3, &press(&list, "🔒 批量建立")), AT)
        .await?;
    assert!(text(&lock).contains("<b>批量工具</b>"), "{}", text(&lock));
    assert!(text(&lock).contains("預設關閉"));
    assert_eq!(labels(&lock), [["✅ 開啟批量工具"], ["« 返回"]]);
    assert_eq!(press(&lock, "« 返回"), format!("lib:ann:{CHAT}:0"));
    for forged in ["on", "", "mk:done", "to", "del"] {
        let error = e
            .handle(&click(4, &format!("pb:{CHAT}:{forged}")), AT)
            .await
            .unwrap_err();
        assert_eq!(refused(error), "批量工具尚未開啟，請先在定時消息頁開啟。");
    }
    // A member cannot switch them on.
    let error = e
        .handle(&click_as(5, MEMBER, &format!("pb:{CHAT}:sw:1")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "只有業主和業主授權的人可以操作機器人。");
    let stored: Value = e.db.settings(&e.scope(CHAT), "postbatch").await?;
    assert!(stored.is_null());
    let error = e
        .handle(&click(6, &format!("pb:{CHAT}:sw:2")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "按鈕已失效，請重新開啟選單。");
    // The owner switches them on: back on the list, which now has them.
    let list = e
        .handle(&click(7, &press(&lock, "✅ 開啟批量工具")), AT)
        .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "postbatch").await?;
    assert_eq!(stored["enabled"], true);
    assert_eq!(
        audits(&e, CHAT, "setting_changed").await?,
        [json!({"module":"postbatch","field":"enabled"})]
    );
    assert_eq!(labels(&list)[1], ["⊕ 新增", "📦 批量建立"]);
    assert_eq!(labels(&list)[2], ["✏️ 批次修改"]);
    assert_eq!(press(&list, "✏️ 批次修改"), format!("pb:{CHAT}"));
    let page = e.handle(&click(8, &press(&list, "💬 消息1")), AT).await?;
    let after = labels(&page);
    assert_eq!(after[..after.len() - 2], before[..before.len() - 1]);
    assert_eq!(after[after.len() - 2], ["📋 套用到其他群組"]);
    assert_eq!(after[after.len() - 1], ["« 返回", "✏️ 批次修改"]);
    // 批量建立: only the consecutive messages (no 複製到多個時間, 09-28).
    let create = e
        .handle(&click(9, &press(&list, "📦 批量建立")), AT)
        .await?;
    assert_eq!(
        labels(&create),
        [["✅ 完成"], ["🔓 關閉批量工具"], ["« 返回"]]
    );
    let error = e
        .handle(&click(10, &format!("pb:{CHAT}:mk:c")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "按鈕已失效，請重新開啟選單。");
    // Switched off, everything is as it was.
    let list = e
        .handle(&click(11, &press(&create, "🔓 關閉批量工具")), AT)
        .await?;
    assert_eq!(labels(&list)[1], ["⊕ 新增", "🔒 批量建立"]);
    assert_eq!(labels(&list).len(), 3);
    let page = e.handle(&click(12, &press(&list, "💬 消息1")), AT).await?;
    assert_eq!(labels(&page), before);
    // The settings page carries the same switch.
    let settings = e
        .handle(&click(13, &format!("m:{CHAT}:postbatch")), AT)
        .await?;
    assert!(text(&settings).contains("定時消息批量工具"));
    assert!(callbacks(&settings).contains(&format!("s:{CHAT}:postbatch:enabled:true")));
    assert!(callbacks(&settings).contains(&format!("lib:ann:{CHAT}:0")));
    Ok(())
}

#[tokio::test]
async fn bulk_create_turns_each_message_and_each_part_into_a_post() -> Result<()> {
    let (e, _) = setup().await?;
    enable(&e).await?;
    let create = e.handle(&click(1, &format!("pb:{CHAT}:mk")), AT).await?;
    assert!(text(&create).contains("本次已建立：0 則"));
    // Two parts; the second's bold word moves with it (UTF-16 offsets).
    let page = e
        .handle(
            &say(
                10,
                json!({"text":"第一則\n---\n第二則 😀","entities":[{"type":"bold","offset":8,"length":3}]}),
            ),
            AT,
        )
        .await?;
    assert!(text(&page).contains("本次已建立：2 則"), "{}", text(&page));
    // The page is the one the prompt came from; the message is removed.
    assert_eq!(screen(&page).method, "editMessageText");
    assert_eq!(screen(&page).body["message_id"], 11);
    assert!(
        page.iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 10)
    );
    // A photo with its caption is one post; a caption is not split.
    let photo = json!({"photo":[{"file_id":"small","width":9,"height":9},{"file_id":"large","width":90,"height":90}],
        "caption":"圖片\n---\n說明"});
    let page = e.handle(&say(11, photo.clone()), AT).await?;
    assert!(text(&page).contains("本次已建立：3 則"));
    // The same update delivered again creates nothing.
    let page = e.handle(&say(11, photo), AT).await?;
    assert!(text(&page).contains("本次已建立：3 則"));
    assert_eq!(posts(&e, CHAT).await?.len(), 3);
    // Neither text nor media; more than twenty parts: refused, still waiting.
    let error = e
        .handle(
            &say(12, json!({"location":{"latitude":1.0,"longitude":2.0}})),
            AT,
        )
        .await
        .unwrap_err();
    assert_eq!(refused(error), "請傳送文字或媒體。");
    let error = e
        .handle(&say(13, json!({"text":"---\n\n==="})), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "請傳送文字或媒體。");
    let many = (1..=21)
        .map(|i| format!("第{i}則"))
        .collect::<Vec<_>>()
        .join("\n---\n");
    let error = e
        .handle(&say(14, json!({"text":many})), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "一則訊息最多拆成 20 則。");
    assert_eq!(posts(&e, CHAT).await?.len(), 3);
    // ✅ 完成: 批次修改 with the three ticked.
    let edit = e.handle(&click(15, &press(&page, "✅ 完成")), AT).await?;
    let shown = text(&edit);
    assert!(
        shown.contains("✅ 已建立 3 則（關閉狀態），已為你勾選，可一起設定後開啟。"),
        "{shown}"
    );
    assert!(shown.contains("已選 3/3 則"));
    assert!(
        shown.contains("✅ 消息 1 - · ❌ 關閉 · 1 小時 發送一次"),
        "{shown}"
    );
    assert_eq!(labels(&edit)[0], ["✅ 消息1", "✅ 消息2", "✅ 消息3"]);
    let made = posts(&e, CHAT).await?;
    let texts: Vec<String> = made.iter().map(|r| item(r).content.text).collect();
    assert_eq!(texts, ["第一則", "第二則 😀", "圖片\n---\n說明"]);
    for record in &made {
        assert_eq!(record.state, "draft");
        assert_eq!(record.next_due, 0);
        assert_eq!(record.owner, OWNER);
        assert_eq!(record.body["title"], "");
        assert!(matches!(
            item(record).schedule,
            Schedule::Interval {
                seconds: 3600,
                origin
            } if origin == AT + 3600
        ));
    }
    assert!(item(&made[0]).content.entities.is_empty());
    assert_eq!(
        item(&made[1]).content.entities,
        [json!({"type":"bold","offset":0,"length":3})]
    );
    let media = item(&made[2]).content;
    assert_eq!(media.file_id.as_deref(), Some("large"));
    assert_eq!(media.media_kind.as_deref(), Some("photo"));
    // After 完成 the messages are ordinary chat again.
    assert!(
        e.handle(&say(16, json!({"text":"hello"})), AT)
            .await?
            .is_empty()
    );
    assert_eq!(posts(&e, CHAT).await?.len(), 3);
    // Past 100 posts nothing of the message is made.
    for i in 0..96 {
        library::create(&e.db, &e.scope(CHAT), "ann", OWNER, &format!("fill{i}"), AT).await?;
    }
    e.handle(&click(17, &format!("pb:{CHAT}:mk")), AT).await?;
    let error = e
        .handle(&say(18, json!({"text":"甲\n---\n乙"})), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "定時消息已達 100 則上限，請先刪除一些。");
    assert_eq!(posts(&e, CHAT).await?.len(), 99);
    e.handle(&say(19, json!({"text":"丙"})), AT).await?;
    assert_eq!(posts(&e, CHAT).await?.len(), 100);
    // …and 新增 of one post keeps to it too.
    let error = e
        .handle(&click(20, &format!("new:ann:{CHAT}")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "定時消息已達 100 則上限，請先刪除一些。");
    Ok(())
}

#[tokio::test]
async fn bulk_edit_changes_only_the_ticked_posts_and_reports_the_rest() -> Result<()> {
    let (e, api) = setup().await?;
    enable(&e).await?;
    let one = post(&e, CHAT, "a", "Morning", json!({})).await?;
    let two = post(&e, CHAT, "b", "", json!({})).await?;
    let three = post(&e, CHAT, "c", "Evening", json!({})).await?;
    let edit = e.handle(&click(1, &format!("pb:{CHAT}")), AT).await?;
    assert!(text(&edit).contains("已選 0/3 則"));
    assert_eq!(labels(&edit)[0], ["❌ 消息1", "❌ 消息2", "❌ 消息3"]);
    let edit = e.handle(&click(2, &press(&edit, "❌ 消息1")), AT).await?;
    let edit = e.handle(&click(3, &press(&edit, "❌ 消息2")), AT).await?;
    assert_eq!(labels(&edit)[0], ["✅ 消息1", "✅ 消息2", "❌ 消息3"]);
    assert!(text(&edit).contains("已選 2/3 則"));
    assert_eq!(
        labels(&edit)[2..],
        [
            vec!["狀態:", "開啟", "✅ 關閉"],
            vec!["刪除上一條", "是", "✅ 否"],
            vec!["⏳ 延後刪除上一條"],
            vec!["📌 置頂:", "是", "✅ 否"],
            vec!["🔁 間隔時間", "🕘 設定時段"],
            vec!["📅 開始日期", "📅 結束日期"],
            vec!["📋 套用到其他群組"],
            vec!["🗑 刪除所選"],
            vec!["« 返回"],
        ]
    );
    assert_eq!(labels(&edit)[1], ["☑️ 全選", "⬜ 全不選"]);
    // 開啟: the first goes on; the empty second says why; the third is untouched.
    let edit = e.handle(&click(4, &press(&edit, "開啟")), AT).await?;
    let shown = text(&edit);
    assert!(shown.contains("✅ 已修改 1 則。"), "{shown}");
    assert!(shown.contains("⚠️ 消息 2：請先設定文字或媒體。"), "{shown}");
    let now = |r: &Record| r.id.clone();
    let get = |id: String| {
        let e = &e;
        async move { library::get(&e.db, &e.tenant, &id).await }
    };
    let first = get(now(&one)).await?;
    assert_eq!(first.state, "active");
    assert_eq!(first.next_due, AT + 3600);
    assert_eq!(get(now(&two)).await?.state, "draft");
    assert_eq!(get(now(&three)).await?.revision, three.revision);
    // Its send is queued; changing the interval cancels the queued one.
    schedule_once(&e, AT + 3600).await?;
    let queued: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("lib:{}:{}:%", e.tenant, one.id))
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(queued, ["pending"]);
    let presets = e
        .handle(&click(5, &press(&edit, "🔁 間隔時間")), AT + 3600)
        .await?;
    assert_eq!(labels(&presets)[0], ["10 分鐘", "30 分鐘", "✅ 1 小時"]);
    assert!(text(&presets).contains("所選 2 則會一起修改"));
    let edit = e
        .handle(&click(6, &press(&presets, "2 小時")), AT + 3600)
        .await?;
    assert!(text(&edit).contains("✅ 已修改 2 則。"), "{}", text(&edit));
    for id in [now(&one), now(&two)] {
        assert!(matches!(
            item(&get(id).await?).schedule,
            Schedule::Interval { seconds: 7200, .. }
        ));
    }
    assert!(matches!(
        item(&get(now(&three)).await?).schedule,
        Schedule::Interval { seconds: 3600, .. }
    ));
    let queued: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("lib:{}:{}:%", e.tenant, one.id))
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(queued, ["cancelled"]);
    // 刪除上一條: 是 for both.
    let edit = e.handle(&click(7, &format!("pb:{CHAT}:dp:1")), AT).await?;
    assert_eq!(labels(&edit)[3], ["刪除上一條", "✅ 是", "否"]);
    // 延後刪除上一條 (10-03): a page of times for both; the finer steps
    // while they share one, each a time of its own to set.
    let delay = e
        .handle(&click(70, &press(&edit, "⏳ 延後刪除上一條")), AT)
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
    let delay = e.handle(&click(71, &press(&delay, "10 分鐘")), AT).await?;
    assert!(
        text(&delay).contains("目前: 10 分鐘") && text(&delay).contains("✅ 已修改 2 則。"),
        "{}",
        text(&delay)
    );
    let delay = e.handle(&click(72, &press(&delay, "+1 分鐘")), AT).await?;
    assert!(text(&delay).contains("目前: 11 分鐘"));
    for id in [now(&one), now(&two)] {
        assert_eq!(item(&get(id).await?).delete_previous_delay, 660);
    }
    assert_eq!(item(&get(now(&three)).await?).delete_previous_delay, 0);
    assert!(
        e.handle(&click(73, &format!("pb:{CHAT}:dl:86401")), AT)
            .await
            .is_err()
    );
    // Posts that differ show no steps.
    let mut body = get(now(&one)).await?.body;
    body["delete_previous_delay"] = json!(60);
    let record = get(now(&one)).await?;
    library::save(&e.db, &record, body, &record.state, OWNER, AT).await?;
    let delay = e.handle(&click(74, &format!("pb:{CHAT}:dl")), AT).await?;
    assert!(text(&delay).contains("目前: 各則不同"));
    assert_eq!(labels(&delay).len(), 5);
    // 置頂 needs the bot's pin right: without it nothing changes at all.
    api.bot_can_pin.store(false, Ordering::SeqCst);
    let error = e
        .handle(&click(8, &format!("pb:{CHAT}:pin:1")), AT)
        .await
        .unwrap_err();
    assert_eq!(
        refused(error),
        "機器人需要「置頂訊息」管理權限，才能開啟置頂。"
    );
    assert!(!item(&get(now(&one)).await?).pin);
    assert!(!item(&get(now(&two)).await?).pin);
    api.bot_can_pin.store(true, Ordering::SeqCst);
    let edit = e.handle(&click(9, &format!("pb:{CHAT}:pin:1")), AT).await?;
    assert_eq!(labels(&edit)[5], ["📌 置頂:", "✅ 是", "否"]);
    for id in [now(&one), now(&two)] {
        let record = get(id).await?;
        assert!(item(&record).pin && item(&record).delete_previous);
    }
    assert!(!item(&get(now(&three)).await?).pin);
    // 關閉: the second already is.
    let edit = e.handle(&click(10, &format!("pb:{CHAT}:off")), AT).await?;
    assert!(text(&edit).contains("✅ 已修改 1 則。"));
    assert!(text(&edit).contains("1 則原本就是這個設定。"));
    assert_eq!(labels(&edit)[2], ["狀態:", "開啟", "✅ 關閉"]);
    let changes = audits(&e, CHAT, "posts_batch_changed").await?;
    assert!(
        changes
            .iter()
            .any(|c| c["field"] == "state" && c["changed"] == 1 && c["failed"] == 1),
        "{changes:?}"
    );
    // Pages of fifteen; 全選 and 全不選 cover every page.
    for i in 0..13 {
        post(&e, CHAT, &format!("more{i}"), "More", json!({})).await?;
    }
    let edit = e.handle(&click(11, &format!("pb:{CHAT}")), AT).await?;
    assert_eq!(labels(&edit)[4], ["❌ 消息13", "❌ 消息14", "❌ 消息15"]);
    assert_eq!(labels(&edit)[5], ["▶"]);
    let next = e.handle(&click(12, &press(&edit, "▶")), AT).await?;
    assert_eq!(labels(&next)[0], ["❌ 消息16"]);
    assert_eq!(labels(&next)[1], ["◀"]);
    let next = e.handle(&click(13, &press(&next, "☑️ 全選")), AT).await?;
    assert!(text(&next).contains("已選 16/16 則"));
    assert_eq!(labels(&next)[0], ["✅ 消息16"]);
    let next = e.handle(&click(14, &press(&next, "⬜ 全不選")), AT).await?;
    assert!(text(&next).contains("已選 0/16 則"));
    let error = e
        .handle(&click(15, &format!("pb:{CHAT}:on")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "請先勾選要修改的消息。");
    // A forged tick of another chat's post is ignored.
    let elsewhere = post(&e, OTHER, "x", "Other", json!({})).await?;
    let edit = e
        .handle(&click(16, &format!("pb:{CHAT}:k:{}:0", elsewhere.id)), AT)
        .await?;
    assert!(text(&edit).contains("已選 0/16 則"));
    Ok(())
}

#[tokio::test]
async fn bulk_edit_hours_dates_and_custom_schedule_by_input() -> Result<()> {
    let (e, _) = setup().await?;
    enable(&e).await?;
    let one = post(&e, CHAT, "a", "Morning", json!({})).await?;
    let two = post(&e, CHAT, "b", "Noon", json!({})).await?;
    let edit = e.handle(&click(1, &format!("pb:{CHAT}:all:0")), AT).await?;
    assert!(text(&edit).contains("已選 2/2 則"));
    let items = || async {
        let mut all = vec![];
        for id in [&one.id, &two.id] {
            all.push(item(&library::get(&e.db, &e.tenant, id).await?));
        }
        anyhow::Ok(all)
    };
    // Hours, typed: both posts, the input removed and the page updated in place.
    let prompt = e
        .handle(&click(2, &press(&edit, "🕘 設定時段")), AT)
        .await?;
    assert_eq!(labels(&prompt)[0], ["全天發送"]);
    assert!(text(&prompt).contains("所選 2 則會一起修改"));
    assert!(text(&prompt).contains("09:00-22:00"));
    let page = e.handle(&say(3, json!({"text":"09:00-22:00"})), AT).await?;
    assert_eq!(screen(&page).method, "editMessageText");
    assert!(
        page.iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 3)
    );
    assert!(text(&page).contains("✅ 已修改 2 則。"));
    for post in items().await? {
        let window = post.window.unwrap();
        assert_eq!((window.start, window.end), (540, 1320));
        assert_eq!(window.timezone, "Asia/Taipei");
    }
    let prompt = e
        .handle(&click(4, &press(&page, "🕘 設定時段")), AT)
        .await?;
    let page = e.handle(&click(5, &press(&prompt, "全天發送")), AT).await?;
    assert!(text(&page).contains("✅ 已修改 2 則。"));
    assert!(items().await?.iter().all(|p| p.window.is_none()));
    // Dates: an end before the start fails for each, and nothing changes.
    e.handle(&click(6, &press(&page, "📅 開始日期")), AT)
        .await?;
    let page = e.handle(&say(7, json!({"text":"2027-02-01"})), AT).await?;
    let start = parse_day("2027-02-01", "Asia/Taipei", false)?;
    assert!(items().await?.iter().all(|p| p.starts_at == start));
    let prompt = e
        .handle(&click(8, &press(&page, "📅 結束日期")), AT)
        .await?;
    assert_eq!(labels(&prompt)[0], ["清除日期"]);
    let page = e.handle(&say(9, json!({"text":"2027-01-31"})), AT).await?;
    let shown = text(&page);
    assert!(shown.contains("✅ 已修改 0 則。"), "{shown}");
    assert!(
        shown.contains("⚠️ 消息 1：結束日期不能早於開始日期。"),
        "{shown}"
    );
    assert!(
        shown.contains("⚠️ 消息 2：結束日期不能早於開始日期。"),
        "{shown}"
    );
    assert!(items().await?.iter().all(|p| p.ends_at == 0));
    // A typo keeps the prompt open.
    e.handle(&click(10, &press(&page, "📅 結束日期")), AT)
        .await?;
    assert!(
        e.handle(&say(11, json!({"text":"明天"})), AT)
            .await
            .is_err()
    );
    let page = e.handle(&say(12, json!({"text":"-"})), AT).await?;
    assert!(text(&page).contains("✅ 已修改 0 則。"));
    assert!(text(&page).contains("2 則原本就是這個設定。"));
    // A custom schedule, typed.
    let presets = e
        .handle(&click(13, &press(&page, "🔁 間隔時間")), AT)
        .await?;
    e.handle(
        &click(14, &press(&presets, "✏️ 自訂（每週固定時間或單次）")),
        AT,
    )
    .await?;
    e.handle(&say(15, json!({"text":"每週 1,3,5 09:00"})), AT)
        .await?;
    for post in items().await? {
        assert!(matches!(
            post.schedule,
            Schedule::Weekly { hour: 9, minute: 0, ref days, ref timezone }
                if *days == [1, 3, 5] && timezone == "Asia/Taipei"
        ));
    }
    // Every day of the week reads 每天 on the list and the post's page.
    e.handle(&click(16, &format!("pb:{CHAT}:iv:custom")), AT)
        .await?;
    e.handle(&say(17, json!({"text":"每週 1,2,3,4,5,6,7 09:00"})), AT)
        .await?;
    let list = e
        .handle(&click(18, &format!("lib:ann:{CHAT}:0")), AT)
        .await?;
    assert!(
        text(&list).contains("消息 1 名稱:-\n ├狀態: ❌ 關閉\n ├每天 09:00"),
        "{}",
        text(&list)
    );
    let page = e
        .handle(&click(19, &format!("ed:{}:0:view", one.id)), AT)
        .await?;
    assert!(text(&page).contains("🔁 重複間隔: 每天 09:00"));
    // Past its ten minutes, the prompt takes nothing.
    e.handle(&click(20, &format!("pb:{CHAT}:win")), AT).await?;
    assert!(
        e.handle(&say(21, json!({"text":"10:00-12:00"})), AT + 601)
            .await?
            .is_empty()
    );
    assert!(items().await?.iter().all(|p| p.window.is_none()));
    Ok(())
}

#[tokio::test]
async fn bulk_delete_needs_confirmation_and_a_fresh_selection() -> Result<()> {
    let (e, _) = setup().await?;
    enable(&e).await?;
    let one = post(&e, CHAT, "a", "One", json!({})).await?;
    let two = post(&e, CHAT, "b", "Two", json!({})).await?;
    let three = post(&e, CHAT, "c", "Three", json!({})).await?;
    e.handle(&click(1, &format!("pb:{CHAT}:k:{}:0", one.id)), AT)
        .await?;
    let edit = e
        .handle(&click(2, &format!("pb:{CHAT}:k:{}:0", two.id)), AT)
        .await?;
    let ask = e.handle(&click(3, &press(&edit, "🗑 刪除所選")), AT).await?;
    assert_eq!(text(&ask), "⚠️ 確定刪除所選 2 則定時消息？刪除後不再發送。");
    assert_eq!(labels(&ask), [["✅ 確認", "❌ 取消"]]);
    // 取消 changes nothing.
    let back = e.handle(&click(4, &press(&ask, "❌ 取消")), AT).await?;
    assert!(text(&back).contains("已選 2/3 則"));
    assert_eq!(posts(&e, CHAT).await?.len(), 3);
    let confirm = press(&ask, "✅ 確認");
    let edit = e.handle(&click(5, &confirm), AT).await?;
    assert!(text(&edit).contains("✅ 已刪除 2 則。"), "{}", text(&edit));
    assert!(text(&edit).contains("已選 0/1 則"));
    for id in [&one.id, &two.id] {
        assert_eq!(library::get(&e.db, &e.tenant, id).await?.state, "archived");
    }
    let left = posts(&e, CHAT).await?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, three.id);
    // The same confirmation again (or any stale one) is refused.
    let error = e.handle(&click(6, &confirm), AT).await.unwrap_err();
    assert_eq!(refused(error), "選擇已變更，請重新確認。");
    assert_eq!(
        library::get(&e.db, &e.tenant, &three.id).await?.state,
        "draft"
    );
    let changes = audits(&e, CHAT, "posts_batch_changed").await?;
    assert_eq!(changes, [json!({"field":"archive","changed":2,"failed":0})]);
    // Nothing ticked: nothing to delete.
    let error = e
        .handle(&click(7, &format!("pb:{CHAT}:del")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "請先勾選要修改的消息。");
    Ok(())
}

#[tokio::test]
async fn copy_to_other_groups_checks_rights_live_in_every_target() -> Result<()> {
    let (e, api) = setup().await?;
    enable(&e).await?;
    let buttons = json!([[{"text":"Site","url":"https://example.com"}]]);
    let one = post(&e, CHAT, "a", "Morning", json!({"pin":true})).await?;
    let mut body = one.body.clone();
    body["content"]["buttons"] = buttons.clone();
    let one = library::save(&e.db, &one, body, "active", OWNER, AT).await?;
    let two = post(&e, CHAT, "b", "Evening", json!({"delete_previous":true})).await?;
    let edit = e.handle(&click(1, &format!("pb:{CHAT}:all:0")), AT).await?;
    let targets = e
        .handle(&click(2, &press(&edit, "📋 套用到其他群組")), AT)
        .await?;
    let shown = text(&targets);
    assert!(shown.contains("複製出來的消息都是關閉狀態"), "{shown}");
    assert!(shown.contains("要複製：消息 1、消息 2"));
    assert!(shown.contains("已選群組：0 個"));
    let names: Vec<String> = labels(&targets).into_iter().flatten().collect();
    assert!(names.contains(&"❌ 乙群".to_owned()), "{names:?}");
    for absent in ["甲群", "丙群", "丁頻道"] {
        assert!(!names.iter().any(|n| n.contains(absent)), "{names:?}");
    }
    assert!(!names.iter().any(|n| n.starts_with("✅ 複製到")));
    // Forged targets: a member only, this chat itself, a channel whose bot
    // they may not operate (not its owner, not on its 授權名單, 1.1).
    let forged = |target: i64| format!("pb:{CHAT}:tg:{target}:0");
    let error = e.handle(&click(3, &forged(THIRD)), AT).await.unwrap_err();
    assert_eq!(refused(error), "只有業主和業主授權的人可以操作機器人。");
    let error = e.handle(&click(4, &forged(CHAT)), AT).await.unwrap_err();
    assert_eq!(refused(error), "按鈕已失效，請重新開啟選單。");
    let error = e.handle(&click(5, &forged(CHANNEL)), AT).await.unwrap_err();
    assert_eq!(refused(error), "只有業主和業主授權的人可以操作機器人。");
    let targets = e.handle(&click(6, &press(&targets, "❌ 乙群")), AT).await?;
    assert!(text(&targets).contains("已選群組：1 個"));
    let ask = e
        .handle(&click(7, &press(&targets, "✅ 複製到 1 個群組")), AT)
        .await?;
    assert_eq!(
        text(&ask),
        "⚠️ 將 2 則消息複製到 1 個群組，共建立 2 則（關閉狀態）。確定？"
    );
    assert_eq!(labels(&ask), [["✅ 確認", "❌ 取消"]]);
    let result = e.handle(&click(8, &press(&ask, "✅ 確認")), AT).await?;
    assert!(
        text(&result).contains("✅ 乙群：已複製 2 則"),
        "{}",
        text(&result)
    );
    assert_eq!(labels(&result), [["⏱ 乙群"], ["« 返回"]]);
    assert_eq!(press(&result, "⏱ 乙群"), format!("lib:ann:{OTHER}:0"));
    let copies = posts(&e, OTHER).await?;
    assert_eq!(copies.len(), 2);
    for (copy, source) in copies.iter().zip([&one, &two]) {
        assert_ne!(copy.id, source.id);
        assert_eq!(copy.state, "draft");
        assert_eq!(copy.next_due, 0);
        assert_eq!(copy.owner, OWNER);
        assert_eq!(copy.body["enabled"], false);
        assert_eq!(item(copy).content.text, item(source).content.text);
        assert_eq!(item(copy).pin, item(source).pin);
        assert_eq!(item(copy).delete_previous, item(source).delete_previous);
    }
    assert_eq!(copies[0].body["content"]["buttons"], buttons);
    // The sources are as they were.
    let sources = posts(&e, CHAT).await?;
    assert_eq!(sources[0].revision, one.revision);
    assert_eq!(sources[0].state, "active");
    assert_eq!(sources[1].revision, two.revision);
    let copied = audits(&e, CHAT, "posts_copied").await?;
    assert_eq!(copied[0]["targets"], json!([OTHER]));
    assert_eq!(copied[0]["posts"], json!([one.id, two.id]));
    let arrived = audits(&e, OTHER, "posts_copied_in").await?;
    assert_eq!(arrived[0]["from"], CHAT);
    assert_eq!(arrived[0]["posts"].as_array().unwrap().len(), 2);
    // The bot cannot pin in 乙群: the copies come unpinned, and the result says so.
    let copy_again = |n: i64| {
        let e = &e;
        async move {
            let targets = e.handle(&click(n, &format!("pb:{CHAT}:to")), AT).await?;
            let targets = e
                .handle(&click(n + 1, &press(&targets, "❌ 乙群")), AT)
                .await?;
            e.handle(&click(n + 2, &press(&targets, "✅ 複製到 1 個群組")), AT)
                .await
        }
    };
    api.other_no_pin.store(true, Ordering::SeqCst);
    let ask = copy_again(10).await?;
    let result = e.handle(&click(13, &press(&ask, "✅ 確認")), AT).await?;
    assert!(
        text(&result).contains("✅ 乙群：已複製 2 則（機器人沒有置頂權限，已關閉置頂）"),
        "{}",
        text(&result)
    );
    let first: Vec<String> = copies.iter().map(|c| c.id.clone()).collect();
    let copies = posts(&e, OTHER).await?;
    assert_eq!(copies.len(), 4);
    let again: Vec<&Record> = copies.iter().filter(|c| !first.contains(&c.id)).collect();
    assert_eq!(again.len(), 2);
    assert!(again.iter().all(|c| !item(c).pin));
    api.other_no_pin.store(false, Ordering::SeqCst);
    // Rights taken away before the confirmation: asked live, nothing made.
    let ask = copy_again(20).await?;
    api.other_revoked.store(true, Ordering::SeqCst);
    let result = e.handle(&click(23, &press(&ask, "✅ 確認")), AT).await?;
    assert!(
        text(&result).contains("❌ 乙群：只有業主和業主授權的人可以操作機器人。"),
        "{}",
        text(&result)
    );
    assert_eq!(labels(&result), [["« 返回"]]);
    assert_eq!(posts(&e, OTHER).await?.len(), 4);
    api.other_revoked.store(false, Ordering::SeqCst);
    // A full target fails alone; the other target gets its copies.
    e.bind(FOURTH, OWNER).await?;
    for i in 0..96 {
        library::create(
            &e.db,
            &e.scope(OTHER),
            "ann",
            OWNER,
            &format!("fill{i}"),
            AT,
        )
        .await?;
    }
    let targets = e.handle(&click(30, &format!("pb:{CHAT}:to")), AT).await?;
    let targets = e
        .handle(&click(31, &press(&targets, "☑️ 全選")), AT)
        .await?;
    assert!(text(&targets).contains("已選群組：2 個"));
    let ask = e
        .handle(&click(32, &press(&targets, "✅ 複製到 2 個群組")), AT)
        .await?;
    let result = e.handle(&click(33, &press(&ask, "✅ 確認")), AT).await?;
    let shown = text(&result);
    assert!(
        shown.contains("❌ 乙群：定時消息已達 100 則上限，請先刪除一些。"),
        "{shown}"
    );
    assert!(shown.contains("✅ 戊群：已複製 2 則"), "{shown}");
    assert_eq!(posts(&e, OTHER).await?.len(), 100);
    assert_eq!(posts(&e, FOURTH).await?.len(), 2);
    let copied = audits(&e, CHAT, "posts_copied").await?;
    assert!(
        copied
            .iter()
            .any(|c| c["targets"] == json!([FOURTH]) && c["failed"] == json!([OTHER])),
        "{copied:?}"
    );
    Ok(())
}

#[tokio::test]
async fn copy_is_created_once_per_confirmation_and_starts_off() -> Result<()> {
    let (e, api) = setup().await?;
    enable(&e).await?;
    let source = post(&e, CHAT, "a", "Hourly", json!({})).await?;
    library::save(&e.db, &source, source.body.clone(), "active", OWNER, AT).await?;
    e.handle(&click(1, &format!("pb:{CHAT}:cp:{}", source.id)), AT)
        .await?;
    let targets = e
        .handle(&click(2, &format!("pb:{CHAT}:tg:{OTHER}:0")), AT)
        .await?;
    let ask = e
        .handle(&click(3, &press(&targets, "✅ 複製到 1 個群組")), AT)
        .await?;
    let go = press(&ask, "✅ 確認");
    e.handle(&click(4, &go), AT).await?;
    // The same confirmation delivered again makes nothing more.
    let error = e.handle(&click(4, &go), AT).await.unwrap_err();
    assert_eq!(refused(error), "選擇已變更，請重新確認。");
    let copies = posts(&e, OTHER).await?;
    assert_eq!(copies.len(), 1);
    // The ticked chats are cleared and the confirmation is spent.
    let targets = e.handle(&click(5, &format!("pb:{CHAT}:to")), AT).await?;
    assert!(text(&targets).contains("已選群組：0 個"));
    let error = e
        .handle(&click(6, go.trim_end_matches(":yes")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "選擇已變更，請重新確認。");
    // Off: the copy sends nothing while the source goes on sending.
    schedule_once(&e, AT + 3600).await?;
    pump(&e, AT + 3600).await?;
    let sent = api.called("sendMessage");
    assert!(
        sent.iter()
            .any(|b| b["chat_id"] == CHAT && b["text"] == "Hourly")
    );
    assert!(!sent.iter().any(|b| b["chat_id"] == OTHER));
    // Switched on in 乙群, it follows the usual schedule there.
    let copy = &copies[0];
    e.handle(
        &click(7, &format!("ed:{}:{}:on", copy.id, copy.revision)),
        AT + 3600,
    )
    .await?;
    let copy = library::get(&e.db, &e.tenant, &copy.id).await?;
    assert_eq!(copy.state, "active");
    schedule_once(&e, copy.next_due).await?;
    pump(&e, copy.next_due).await?;
    assert!(
        api.called("sendMessage")
            .iter()
            .any(|b| b["chat_id"] == OTHER && b["text"] == "Hourly")
    );
    // A post deleted meanwhile cannot be copied.
    let gone = post(&e, CHAT, "b", "Gone", json!({})).await?;
    library::save(&e.db, &gone, gone.body.clone(), "archived", OWNER, AT).await?;
    let error = e
        .handle(&click(8, &format!("pb:{CHAT}:cp:{}", gone.id)), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "來源消息已刪除，請重新選擇。");
    Ok(())
}

#[tokio::test]
async fn copy_targets_follow_tags_and_deployment_scope() -> Result<()> {
    let (e, api) = setup().await?;
    enable(&e).await?;
    e.bind(FOURTH, OWNER).await?;
    let source = post(&e, CHAT, "a", "Tagged", json!({})).await?;
    let tag = groupcmds::create_tag(&e.db, &e.tenant, OWNER, "客戶群", AT).await?;
    groupcmds::toggle_tag(&e.db, &e.tenant, OWNER, tag, OTHER).await?;
    e.handle(&click(1, &format!("pb:{CHAT}:cp:{}", source.id)), AT)
        .await?;
    let targets = e.handle(&click(2, &format!("pb:{CHAT}:to")), AT).await?;
    assert_eq!(
        labels(&targets)[..4],
        [
            vec!["❌ 乙群"],
            vec!["❌ 戊群"],
            vec!["🏷 客戶群"],
            vec!["☑️ 全選", "⬜ 全不選"],
        ]
    );
    let targets = e
        .handle(&click(3, &press(&targets, "🏷 客戶群")), AT)
        .await?;
    assert_eq!(labels(&targets)[0], ["✅ 乙群"]);
    assert_eq!(labels(&targets)[1], ["❌ 戊群"]);
    assert!(text(&targets).contains("已選群組：1 個"));
    // Deployed for this chat only: the others are not offered, nor taken.
    let scoped = engine(
        e.db.clone(),
        api.clone(),
        e.tenant.clone(),
        Access::restricted([CHAT], [OWNER])?,
    );
    let targets = scoped
        .handle(&click(4, &format!("pb:{CHAT}:tn:0")), AT)
        .await?;
    assert!(text(&targets).contains("目前沒有其他可管理的群組。"));
    assert!(
        !labels(&targets)
            .iter()
            .flatten()
            .any(|l| l.contains("乙群"))
    );
    let error = scoped
        .handle(&click(5, &format!("pb:{CHAT}:tg:{OTHER}:0")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "此群組或帳號不在本次啟用範圍。");
    Ok(())
}

#[tokio::test]
async fn copy_takes_only_the_targets_still_offered() -> Result<()> {
    // 09-29 review: a ticked chat that left the list (the bot removed there)
    // still counted on the confirmation and the result, with no button to
    // untick it.
    let (e, _) = setup().await?;
    enable(&e).await?;
    e.bind(FOURTH, OWNER).await?;
    let source = post(&e, CHAT, "a", "Both", json!({})).await?;
    e.handle(&click(1, &format!("pb:{CHAT}:cp:{}", source.id)), AT)
        .await?;
    let targets = e.handle(&click(2, &format!("pb:{CHAT}:ta:0")), AT).await?;
    assert!(text(&targets).contains("已選群組：2 個"));
    sqlx::query(
        &e.db
            .sql("UPDATE chats SET active=0 WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(FOURTH)
    .execute(&e.db.pool)
    .await?;
    let targets = e.handle(&click(3, &format!("pb:{CHAT}:to")), AT).await?;
    assert!(
        text(&targets).contains("已選群組：1 個"),
        "{}",
        text(&targets)
    );
    let ask = e
        .handle(&click(4, &press(&targets, "✅ 複製到 1 個群組")), AT)
        .await?;
    assert_eq!(
        text(&ask),
        "⚠️ 將 1 則消息複製到 1 個群組，共建立 1 則（關閉狀態）。確定？"
    );
    let result = e.handle(&click(5, &press(&ask, "✅ 確認")), AT).await?;
    let shown = text(&result);
    assert!(shown.contains("✅ 乙群：已複製 1 則"), "{shown}");
    assert!(!shown.contains("戊群"), "{shown}");
    assert_eq!(posts(&e, OTHER).await?.len(), 1);
    assert!(posts(&e, FOURTH).await?.is_empty());
    // A ticked group upgraded to a supergroup stays ticked under its new id.
    const UPGRADED: i64 = -1004444444444;
    e.handle(&click(6, &format!("pb:{CHAT}:tg:{OTHER}:0")), AT)
        .await?;
    sqlx::query(&e.db.sql("INSERT INTO chat_migrations (tenant,old_chat,new_chat,state,evidence,observed_at,applied_at) VALUES (?,?,?,'applied','{}',?,?)"))
        .bind(&e.tenant).bind(OTHER).bind(UPGRADED).bind(AT).bind(AT).execute(&e.db.pool).await?;
    sqlx::query(
        &e.db
            .sql("UPDATE chats SET active=0 WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(OTHER)
    .execute(&e.db.pool)
    .await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'supergroup','乙群新',?)",
    ))
    .bind(&e.tenant)
    .bind(UPGRADED)
    .bind(OWNER)
    .execute(&e.db.pool)
    .await?;
    let targets = e.handle(&click(7, &format!("pb:{CHAT}:to")), AT).await?;
    assert_eq!(labels(&targets)[0], ["✅ 乙群新"]);
    assert!(
        text(&targets).contains("已選群組：1 個"),
        "{}",
        text(&targets)
    );
    let ask = e
        .handle(&click(8, &press(&targets, "✅ 複製到 1 個群組")), AT)
        .await?;
    e.handle(&click(9, &press(&ask, "✅ 確認")), AT).await?;
    assert_eq!(posts(&e, UPGRADED).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn long_results_fit_in_one_message() -> Result<()> {
    // 09-29 review: each post that could not change is a line; with 100
    // ticked, the page outgrew one message (4096 UTF-16 units) and the
    // platform refused it. Lines past the room are only counted.
    let (e, _) = setup().await?;
    enable(&e).await?;
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "en", "Asia/Taipei")
        .await?;
    for i in 0..100 {
        post(
            &e,
            CHAT,
            &format!("p{i}"),
            "Hello",
            json!({"ends_at": AT - 86_400}),
        )
        .await?;
    }
    e.handle(&click(1, &format!("pb:{CHAT}:all:0")), AT).await?;
    let page = e.handle(&click(2, &format!("pb:{CHAT}:on")), AT).await?;
    let shown = text(&page);
    assert!(shown.encode_utf16().count() <= 4096, "{shown}");
    assert!(shown.contains("✅ Changed 0."), "{shown}");
    let listed = shown.matches("⚠️ Post ").count();
    assert!(listed >= 10, "{shown}");
    assert!(
        shown.ends_with(&format!("…and {} more lines not listed", 100 - listed)),
        "{shown}"
    );
    assert!(posts(&e, CHAT).await?.iter().all(|r| r.state == "draft"));
    Ok(())
}

#[tokio::test]
async fn a_new_post_comes_after_a_batch_made_the_same_second() -> Result<()> {
    // 09-29 review: a batch numbers its posts a few seconds ahead; 新增 right
    // after it landed in the middle of the batch, off the page it opened.
    let (e, _) = setup().await?;
    enable(&e).await?;
    e.handle(&click(1, &format!("pb:{CHAT}:mk")), AT).await?;
    let many = (1..=12)
        .map(|i| format!("第{i}則"))
        .collect::<Vec<_>>()
        .join("\n---\n");
    e.handle(&say(2, json!({"text":many})), AT).await?;
    let before: Vec<String> = posts(&e, CHAT).await?.into_iter().map(|r| r.id).collect();
    assert_eq!(before.len(), 12);
    let list = e.handle(&click(3, &format!("new:ann:{CHAT}")), AT).await?;
    let after = posts(&e, CHAT).await?;
    assert_eq!(after.len(), 13);
    let new = &after.last().unwrap().id;
    assert!(!before.contains(new));
    assert!(
        callbacks(&list).contains(&format!("ed:{new}:0:view")),
        "{:?}",
        labels(&list)
    );
    Ok(())
}

#[tokio::test]
async fn batch_callbacks_fit_in_64_bytes() -> Result<()> {
    let (e, _) = setup().await?;
    e.bind(FOURTH, OWNER).await?;
    let tag = groupcmds::create_tag(&e.db, &e.tenant, OWNER, "客戶群", AT).await?;
    groupcmds::toggle_tag(&e.db, &e.tenant, OWNER, tag, OTHER).await?;
    let mut seen = vec![];
    let mut visit = |effects: &[Effect]| seen.extend(callbacks(effects));
    visit(&e.handle(&click(1, &format!("pb:{CHAT}:mk")), AT).await?);
    enable(&e).await?;
    for i in 0..17 {
        post(&e, CHAT, &format!("p{i}"), "Post", json!({"pin":true})).await?;
    }
    let first = posts(&e, CHAT).await?[0].clone();
    assert_eq!(first.id.len(), 24);
    let pages = [
        format!("pb:{CHAT}:mk"),
        format!("pb:{CHAT}:all:0"),
        format!("pb:{CHAT}:p:1"),
        format!("pb:{CHAT}:iv"),
        format!("pb:{CHAT}:dl"),
        format!("pb:{CHAT}:dl:86400"),
        format!("pb:{CHAT}:win"),
        format!("pb:{CHAT}:sd"),
        format!("pb:{CHAT}:ed"),
        format!("pb:{CHAT}:iv:custom"),
        format!("pb:{CHAT}:del"),
        format!("pb:{CHAT}:ta:0"),
        format!("ed:{}:0:view", first.id),
    ];
    for (index, data) in pages.iter().enumerate() {
        visit(&e.handle(&click(10 + index as i64, data), AT).await?);
    }
    let targets = e.handle(&click(30, &format!("pb:{CHAT}:to")), AT).await?;
    visit(&targets);
    let ask = e
        .handle(&click(31, &press(&targets, "✅ 複製到 2 個群組")), AT)
        .await?;
    visit(&ask);
    let result = e.handle(&click(32, &press(&ask, "✅ 確認")), AT).await?;
    visit(&result);
    assert!(seen.iter().any(|c| c.starts_with(&format!("pb:{CHAT}:k:"))));
    assert!(
        seen.iter()
            .any(|c| c.starts_with(&format!("pb:{CHAT}:tg:")))
    );
    assert!(
        seen.iter()
            .any(|c| c.starts_with(&format!("pb:{CHAT}:go:")))
    );
    assert!(
        seen.iter()
            .any(|c| c.starts_with(&format!("pb:{CHAT}:cp:")))
    );
    for data in &seen {
        assert!(data.len() <= 64, "{data}");
        assert!(
            ["pb:", "lib:", "ed:", "noop"]
                .iter()
                .any(|p| data.starts_with(p)),
            "{data}"
        );
    }
    Ok(())
}

#[test]
fn split_blocks_keeps_formatting_across_utf16_offsets() {
    // 😀 is two UTF-16 units; parts end at ---, ——— and ===.
    let text = "😀 甲\n---\n乙 😀 丙\n———\n\n丁\n===\n   \n";
    let entities = [
        json!({"type":"bold","offset":3,"length":1}),
        json!({"type":"italic","offset":11,"length":2}),
        json!({"type":"underline","offset":14,"length":1}),
        json!({"type":"code","offset":21,"length":1}),
        // From 甲 into the second part: dropped.
        json!({"type":"strikethrough","offset":3,"length":10}),
    ];
    let parts = split_blocks(text, &entities);
    assert_eq!(
        parts,
        [
            (
                "😀 甲".to_owned(),
                vec![json!({"type":"bold","offset":3,"length":1})]
            ),
            (
                "乙 😀 丙".to_owned(),
                vec![
                    json!({"type":"italic","offset":2,"length":2}),
                    json!({"type":"underline","offset":5,"length":1}),
                ]
            ),
            (
                "丁".to_owned(),
                vec![json!({"type":"code","offset":0,"length":1})]
            ),
        ]
    );
    // No separator line (two dashes are not one): the text as it is.
    let plain = " a--b\n--\nc ";
    let bold = [json!({"type":"bold","offset":1,"length":1})];
    assert_eq!(
        split_blocks(plain, &bold),
        [(plain.to_owned(), bold.to_vec())]
    );
    // Only separators: nothing.
    assert!(split_blocks("---\n\n=====", &[]).is_empty());
    // A format reaching into the blank lines around a part keeps its text.
    assert_eq!(
        split_blocks(
            "甲\n\n---\n乙",
            &[json!({"type":"bold","offset":0,"length":3})]
        ),
        [
            (
                "甲".to_owned(),
                vec![json!({"type":"bold","offset":0,"length":1})]
            ),
            ("乙".to_owned(), vec![]),
        ]
    );
}
