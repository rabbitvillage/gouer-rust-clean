//! Advertising page (09-26, owner request): the owners' /ads command manages
//! the start screen's sponsors and help channel (09-28: the official channel
//! renamed, with a name of the owner's own); others cannot.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        ads::{self, Ads, HomeText},
        api::{ApiError, BotApi},
        editor::error_text,
        emoji,
        engine::Engine,
        home::{self, Home},
    },
    db::Database,
    model::{Effect, Scope, Update, User},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex, Once,
    atomic::{AtomicI64, Ordering},
};

const AT: i64 = 1_800_000_000;
/// The owner named in GOUER_OWNER_USERS for this test binary.
const OWNER: i64 = 2;
const OTHER: i64 = 3;
const BOT: i64 = 99;

fn owners_configured() {
    static SET: Once = Once::new();
    // SAFETY: set once, before this binary's tests read it; every test in
    // this binary uses the same value.
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            sequence: AtomicI64::new(500),
        }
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
            "getMyCommands" => json!([{"command":"start","description":"開始"}]),
            "sendMessage" | "sendPhoto" | "sendVideo" | "sendAnimation" => {
                json!({"message_id":self.sequence.fetch_add(1, Ordering::SeqCst),"date":AT,"chat":{"id":body["chat_id"]}})
            }
            "editMessageText" => {
                json!({"message_id":body["message_id"],"date":AT,"chat":{"id":body["chat_id"]}})
            }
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
    owners_configured();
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
    for user in [OWNER, OTHER] {
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    Ok((e, api))
}
fn say(id: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":from,"first_name":"O"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn text(id: i64, from: i64, text: &str) -> Update {
    say(id, from, json!({"text":text}))
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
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
fn shown(effects: &[Effect]) -> String {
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
fn refused(error: anyhow::Error) -> String {
    error_text(&error, "zh-TW").unwrap_or_else(|| format!("uncurated: {error}"))
}
/// The start screen's rows as someone else sees them.
async fn home_rows(e: &Engine, id: i64) -> Result<Vec<Value>> {
    let home = e.handle(&click(id, OTHER, "home"), AT).await?;
    Ok(screen(&home).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .clone())
}
/// Every button's callback on a page, none past 64 bytes.
fn short_callbacks(effects: &[Effect]) {
    for row in screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
    {
        for button in row.as_array().unwrap() {
            if let Some(data) = button["callback_data"].as_str() {
                assert!(data.len() <= 64, "{data}");
            }
        }
    }
}

#[tokio::test]
async fn owners_manage_sponsors_and_the_start_screen_shows_them() -> Result<()> {
    let (e, _) = setup().await?;
    // Someone else: the command is not theirs.
    let error = e.handle(&text(1, OTHER, "/ads"), AT).await.unwrap_err();
    assert_eq!(refused(error), "此指令只限業主使用。");
    // The owner's page, empty at first.
    let page = e.handle(&text(2, OWNER, "/ads"), AT).await?;
    let body = shown(&page);
    // Its title leads with the premium 📢 since 09-29 (R27).
    assert!(
        body.contains("<tg-emoji emoji-id=\"5771695636411847302\">📢</tg-emoji> <b>廣告管理</b>"),
        "{body}"
    );
    assert!(body.contains("贊助商 (0/5):\n（尚未設定）"));
    assert!(
        body.contains("幫助頻道: -\n按鈕名稱: 幫助頻道（預設）"),
        "{body}"
    );
    // 群內廣告 (09-28, tests/group_ads.rs) takes the two rows above the last.
    assert_eq!(
        labels(&page),
        vec![
            vec!["⊕ 新增贊助商"],
            vec!["📣 設定幫助頻道"],
            vec!["✏️ 按鈕名稱"],
            // 首頁文案 (10-04): the start screen's own text and picture.
            vec!["📝 首頁文字", "🖼 首頁圖片"],
            vec!["✏️ 廣告內容", "🔗 廣告按鈕"],
            vec!["🏘 投放群組", "✅ 開啟群內廣告"],
            // 自動刪除／下次發送 (10-04): 否, or a typed time.
            vec!["自動刪除:", "✅ 否"],
            vec!["✏️ 自訂刪除時間"],
            vec!["下次發送:", "✅ 否"],
            vec!["✏️ 自訂下次發送時間"],
            // 平台廣告 (10-10): the clones' switches, off as they start.
            vec!["🧬 克隆首頁 ❌", "🧬 克隆群內廣告 ❌"],
            vec!["🏠 看首頁效果"]
        ]
    );
    // Add one as `文字 | 網址` (a query string keeps its &).
    let prompt = e
        .handle(&click(3, OWNER, &press(&page, "⊕ 新增贊助商")), AT)
        .await?;
    assert!(shown(&prompt).contains("文字 | https://網址"));
    let page = e
        .handle(
            &text(4, OWNER, "某某交易所 | https://example.com/?a=1&b=2"),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("1. 🏅 <a href=\"https://example.com/?a=1&amp;b=2\">某某交易所</a>"),
        "{}",
        shown(&page)
    );
    // Add a second one as a hyperlinked text, then move it up.
    e.handle(&click(5, OWNER, &press(&page, "⊕ 新增贊助商")), AT)
        .await?;
    let page = e
        .handle(
            &say(
                6,
                OWNER,
                json!({"text":"第二家","entities":[{"type":"text_link","offset":0,"length":3,"url":"https://second.example"}]}),
            ),
            AT,
        )
        .await?;
    assert_eq!(labels(&page)[1], ["✏️ 2. 第二家", "⬆", "🗑"]);
    let page = e.handle(&click(7, OWNER, &press(&page, "⬆")), AT).await?;
    assert_eq!(labels(&page)[0], ["✏️ 1. 第二家", "🗑"]);
    // Replace the first one.
    e.handle(&click(8, OWNER, &press(&page, "✏️ 1. 第二家")), AT)
        .await?;
    let page = e
        .handle(&text(9, OWNER, "改名 | https://renamed.example"), AT)
        .await?;
    assert!(shown(&page).contains("1. 🏅 <a href=\"https://renamed.example\">改名</a>"));
    // The help channel from its @name.
    e.handle(&click(10, OWNER, &press(&page, "📣 設定幫助頻道")), AT)
        .await?;
    let page = e.handle(&text(11, OWNER, "@official_ch"), AT).await?;
    assert!(shown(&page).contains("幫助頻道: https://t.me/official_ch"));
    // Everyone's start screen shows it, without a link preview.
    let home = e.handle(&click(12, OTHER, "home"), AT).await?;
    let greeting = shown(&home);
    assert!(
        greeting.contains("我們的贊助商：\n🏅 <a href=\"https://renamed.example\">改名</a>\n🏅")
    );
    assert!(greeting.contains("某某交易所"));
    assert_eq!(
        screen(&home).body["link_preview_options"]["is_disabled"],
        true
    );
    let rows = screen(&home).body["reply_markup"]["inline_keyboard"].clone();
    assert_eq!(rows[3][0]["url"], "https://t.me/official_ch");
    // Delete asks first; removing the channel hides its button.
    let confirm = e.handle(&click(13, OWNER, &press(&page, "🗑")), AT).await?;
    assert!(shown(&confirm).contains("確定刪除這則贊助商？"));
    let page = e
        .handle(&click(14, OWNER, &press(&confirm, "確認刪除")), AT)
        .await?;
    assert!(shown(&page).contains("贊助商 (1/5)"));
    let page = e
        .handle(&click(15, OWNER, &press(&page, "🗑 移除")), AT)
        .await?;
    assert!(shown(&page).contains("幫助頻道: -"));
    let stored = ads::load(&e.db, &e.tenant).await?;
    assert_eq!(stored.sponsors.len(), 1);
    assert_eq!(stored.sponsors[0].text, "某某交易所");
    assert!(stored.official.is_empty());
    // Every change is audited under the owner.
    let changes: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND user_id=? AND action LIKE 'ads_%'",
    ))
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(changes, 7);
    // Someone else's click on an owner's button does nothing.
    let error = e
        .handle(&click(16, OTHER, &press(&page, "📣 設定幫助頻道")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "此指令只限業主使用。");
    Ok(())
}

#[tokio::test]
async fn stale_pages_bad_input_and_the_limit_are_refused() -> Result<()> {
    let (e, _) = setup().await?;
    let first = e.handle(&text(1, OWNER, "/ads"), AT).await?;
    // Another page changes the ads; the older page's buttons are stale.
    let second = e.handle(&text(2, OWNER, "/ads"), AT).await?;
    e.handle(&click(3, OWNER, &press(&second, "📣 設定幫助頻道")), AT)
        .await?;
    e.handle(&text(4, OWNER, "https://t.me/news"), AT).await?;
    let error = e
        .handle(&click(5, OWNER, &press(&first, "⊕ 新增贊助商")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "廣告內容剛被修改，請重新開啟 /ads 再操作。");
    // Malformed sponsors are explained and nothing is stored.
    let page = e.handle(&text(6, OWNER, "/ads"), AT).await?;
    e.handle(&click(7, OWNER, &press(&page, "⊕ 新增贊助商")), AT)
        .await?;
    for (id, input, reason) in [
        (
            8,
            "沒有網址",
            "格式：文字 | https://網址，例如：某某交易所 | https://example.com",
        ),
        (
            9,
            "名字 | http://insecure.example",
            "網址需以 https:// 或 tg:// 開頭，且不能有空白。",
        ),
        (
            10,
            &*format!("{} | https://long.example", "長".repeat(61)),
            "贊助商文字需為 1 至 60 字的一行。",
        ),
    ] {
        let error = e.handle(&text(id, OWNER, input), AT).await.unwrap_err();
        assert_eq!(refused(error), reason, "{input}");
    }
    assert!(ads::load(&e.db, &e.tenant).await?.sponsors.is_empty());
    // Five at most: then the add button is gone.
    let mut page = e.handle(&text(11, OWNER, "/ads"), AT).await?;
    for n in 0..5 {
        e.handle(&click(20 + n, OWNER, &press(&page, "⊕ 新增贊助商")), AT)
            .await?;
        page = e
            .handle(
                &text(30 + n, OWNER, &format!("S{n} | https://s{n}.example")),
                AT,
            )
            .await?;
    }
    assert!(shown(&page).contains("贊助商 (5/5)"));
    assert!(labels(&page).iter().all(|row| row[0] != "⊕ 新增贊助商"));
    Ok(())
}

#[tokio::test]
async fn only_the_owners_own_command_menu_can_be_set() -> Result<()> {
    let (e, api) = setup().await?;
    ads::register_owner_commands(&e).await;
    let calls = api.calls.lock().unwrap().clone();
    let set: Vec<&Value> = calls
        .iter()
        .filter(|(m, _)| m == "setMyCommands")
        .map(|(_, b)| b)
        .collect();
    assert_eq!(set.len(), 1);
    assert_eq!(set[0]["scope"], json!({"type":"chat","chat_id":OWNER}));
    assert_eq!(
        set[0]["commands"],
        json!([
            {"command":"start","description":"開始使用"},
            {"command":"manage","description":"管理面板"},
            {"command":"help","description":"指令說明"},
            {"command":"id","description":"查看編號"},
            {"command":"cancel","description":"取消輸入"},
            {"command":"ads","description":"廣告管理（業主）"},
            {"command":"ai","description":"AI 服務（業主）"},
            {"command":"trc20","description":"付費克隆收款（業主）"},
            {"command":"admins","description":"授權名單（業主）"},
            {"command":"broadcast","description":"廣播給啟用人（業主）"},
            {"command":"amnesty","description":"解除：全群解封、解禁言（業主）"}
        ])
    );
    // The deployment scope lets through one chat's own menu only: a private
    // chat (/ads) or, since 群組命令, an enabled group; never the menu
    // everyone else sees.
    let managed = Access::managed();
    assert!(managed.request("getMyCommands", &json!({})));
    assert!(managed.request(
        "setMyCommands",
        &json!({"commands":[],"scope":{"type":"chat","chat_id":OWNER}})
    ));
    assert!(!managed.request("setMyCommands", &json!({"commands":[]})));
    assert!(!managed.request("deleteMyCommands", &json!({})));
    // 10-01: the default menus by kind of chat are the bot's own.
    for kind in [
        "all_private_chats",
        "all_group_chats",
        "all_chat_administrators",
    ] {
        assert!(managed.request(
            "setMyCommands",
            &json!({"commands":[],"scope":{"type":kind}})
        ));
    }
    assert!(!managed.request(
        "setMyCommands",
        &json!({"commands":[],"scope":{"type":"default"}})
    ));
    let restricted = Access::restricted([-1001], [5])?;
    assert!(!restricted.request(
        "setMyCommands",
        &json!({"commands":[],"scope":{"type":"chat","chat_id":OWNER}})
    ));
    assert!(restricted.request(
        "setMyCommands",
        &json!({"commands":[],"scope":{"type":"chat","chat_id":-1001}})
    ));
    assert!(restricted.request(
        "deleteMyCommands",
        &json!({"scope":{"type":"chat","chat_id":-1001}})
    ));
    assert!(!restricted.request(
        "setMyCommands",
        &json!({"commands":[],"scope":{"type":"chat","chat_id":-2002}})
    ));
    // Owner lists are strict: one bad entry means no owner at all.
    assert_eq!(ads::parse_owners("2, 3"), vec![2, 3]);
    assert!(ads::parse_owners("2,abc").is_empty());
    assert!(ads::parse_owners("-5").is_empty());
    let _ = Ads::default();
    Ok(())
}

#[tokio::test]
async fn the_help_channel_button_sits_last_with_its_custom_name() -> Result<()> {
    // 09-28 (the owner's 帮助频道, where the bot's updates and maintenance are
    // announced): the official channel renamed, alone on the last row, with a
    // name of the owner's own; every row above keeps its buttons and places.
    let (e, _) = setup().await?;
    let before = home_rows(&e, 1).await?;
    let places: Vec<Vec<(String, String)>> = before
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|b| {
                    (
                        b["text"].as_str().unwrap().to_owned(),
                        b["callback_data"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        })
        .collect();
    let expected = [
        [("設定頻道", "channels:0"), ("設定群組", "groups:0")],
        [
            ("快捷發布", &*format!("lib:mat:{OTHER}:0")),
            ("克隆機器人", "clone"),
        ],
        [("設定時區", "timezones"), ("Languages", "languages")],
    ];
    assert_eq!(
        places.len(),
        3,
        "no help channel before its link: {places:?}"
    );
    for (row, want) in places.iter().zip(&expected) {
        assert_eq!(row.len(), 2);
        for ((label, data), (name, callback)) in row.iter().zip(want) {
            assert!(label.ends_with(name), "{label} / {name}");
            assert_eq!(data, callback);
        }
    }
    // The owner sets the link: the button comes last, named 幫助頻道, its
    // text only the name (the platform draws a link button's arrow itself).
    let page = e.handle(&text(2, OWNER, "/ads"), AT).await?;
    short_callbacks(&page);
    e.handle(&click(3, OWNER, &press(&page, "📣 設定幫助頻道")), AT)
        .await?;
    let page = e.handle(&text(4, OWNER, "@help_ch"), AT).await?;
    assert!(
        shown(&page).contains("幫助頻道: https://t.me/help_ch\n按鈕名稱: 幫助頻道（預設）"),
        "{}",
        shown(&page)
    );
    let rows = home_rows(&e, 5).await?;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[..3], before[..], "the rows above stay as they were");
    let help = rows[3].as_array().unwrap();
    assert_eq!(help.len(), 1, "alone on its row");
    assert!(help[0]["text"].as_str().unwrap().ends_with("幫助頻道"));
    assert!(!help[0]["text"].as_str().unwrap().contains('↗'));
    assert_eq!(help[0]["url"], "https://t.me/help_ch");
    assert!(help[0].get("callback_data").is_none());
    assert_eq!(
        help[0].get("icon_custom_emoji_id"),
        emoji::button("official", "", "home").get("icon_custom_emoji_id"),
        "the loudspeaker"
    );
    let stored = Home::from_ads(&ads::load(&e.db, &e.tenant).await?);
    for (language, name) in [
        ("zh-CN", "帮助频道"),
        ("zh-TW", "幫助頻道"),
        ("en", "Help channel"),
    ] {
        let rows = home::rows(language, OTHER, &stored);
        assert!(
            rows[3][0]["text"].as_str().unwrap().ends_with(name),
            "{language}"
        );
    }
    // A name of the owner's own, trimmed, shown on the page and in every
    // language.
    let prompt = e
        .handle(&click(6, OWNER, &press(&page, "✏️ 按鈕名稱")), AT)
        .await?;
    assert!(
        shown(&prompt).contains("目前名稱: 幫助頻道（預設）"),
        "{}",
        shown(&prompt)
    );
    assert!(shown(&prompt).contains("傳「-」恢復預設名稱"));
    let page = e.handle(&text(7, OWNER, "  更新與維護公告  "), AT).await?;
    assert!(
        shown(&page).contains("按鈕名稱: 更新與維護公告"),
        "{}",
        shown(&page)
    );
    let rows = home_rows(&e, 8).await?;
    assert_eq!(rows[..3], before[..]);
    assert!(
        rows[3][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("更新與維護公告")
    );
    let stored = ads::load(&e.db, &e.tenant).await?;
    assert_eq!(stored.official_label, "更新與維護公告");
    let english = home::rows("en", OTHER, &Home::from_ads(&stored));
    assert!(
        english[3][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("更新與維護公告")
    );
    // The audit keeps the name with the rest.
    let audited: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM audit_log WHERE tenant=? AND user_id=? AND action='ads_changed'",
        ))
        .bind(&e.tenant)
        .bind(OWNER)
        .fetch_all(&e.db.pool)
        .await?;
    assert!(
        audited
            .iter()
            .filter_map(|b| serde_json::from_str::<Value>(b).ok())
            .any(|b| b["official_label"] == "更新與維護公告"),
        "{audited:?}"
    );
    // 「-」: the default name again.
    e.handle(&click(9, OWNER, &press(&page, "✏️ 按鈕名稱")), AT)
        .await?;
    let page = e.handle(&text(10, OWNER, "-"), AT).await?;
    assert!(shown(&page).contains("按鈕名稱: 幫助頻道（預設）"));
    assert!(ads::load(&e.db, &e.tenant).await?.official_label.is_empty());
    let rows = home_rows(&e, 11).await?;
    assert!(rows[3][0]["text"].as_str().unwrap().ends_with("幫助頻道"));
    // Removing the link hides the button and keeps the name for the next one.
    e.handle(&click(12, OWNER, &press(&page, "✏️ 按鈕名稱")), AT)
        .await?;
    let page = e.handle(&text(13, OWNER, "公告頻道"), AT).await?;
    let page = e
        .handle(&click(14, OWNER, &press(&page, "🗑 移除")), AT)
        .await?;
    assert!(
        shown(&page).contains("幫助頻道: -\n按鈕名稱: 公告頻道"),
        "{}",
        shown(&page)
    );
    let stored = ads::load(&e.db, &e.tenant).await?;
    assert!(stored.official.is_empty());
    assert_eq!(stored.official_label, "公告頻道");
    assert_eq!(home_rows(&e, 15).await?, before);
    e.handle(&click(16, OWNER, &press(&page, "📣 設定幫助頻道")), AT)
        .await?;
    let page = e
        .handle(&text(17, OWNER, "https://t.me/+invite"), AT)
        .await?;
    short_callbacks(&page);
    let rows = home_rows(&e, 18).await?;
    assert_eq!(rows[..3], before[..]);
    assert!(rows[3][0]["text"].as_str().unwrap().ends_with("公告頻道"));
    assert_eq!(rows[3][0]["url"], "https://t.me/+invite");
    Ok(())
}

#[tokio::test]
async fn help_channel_name_is_validated_and_owner_only() -> Result<()> {
    let (e, _) = setup().await?;
    let first = e.handle(&text(1, OWNER, "/ads"), AT).await?;
    // Someone else cannot open the name's input.
    let error = e
        .handle(&click(2, OTHER, &press(&first, "✏️ 按鈕名稱")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "此指令只限業主使用。");
    // Too long, two lines or blank: explained, nothing stored, the input
    // stays open for another try.
    e.handle(&click(3, OWNER, &press(&first, "✏️ 按鈕名稱")), AT)
        .await?;
    for (id, input, reason) in [
        (
            4,
            "長".repeat(25),
            "按鈕名稱需為 1 至 24 字；傳「-」恢復預設名稱。",
        ),
        (
            5,
            "第一行\n第二行".to_owned(),
            "按鈕名稱只能一行，不能換行。",
        ),
        (
            6,
            "   ".to_owned(),
            "按鈕名稱需為 1 至 24 字；傳「-」恢復預設名稱。",
        ),
    ] {
        let error = e.handle(&text(id, OWNER, &input), AT).await.unwrap_err();
        assert_eq!(refused(error), reason, "{input}");
    }
    assert!(ads::load(&e.db, &e.tenant).await?.official_label.is_empty());
    let page = e.handle(&text(7, OWNER, &"長".repeat(24)), AT).await?;
    assert!(shown(&page).contains(&format!("按鈕名稱: {}", "長".repeat(24))));
    // The first page is older than that change: its button is refused.
    let error = e
        .handle(&click(8, OWNER, &press(&first, "✏️ 按鈕名稱")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), "廣告內容剛被修改，請重新開啟 /ads 再操作。");
    // An input opened before someone else's change is refused too.
    e.handle(&click(9, OWNER, &press(&page, "✏️ 按鈕名稱")), AT)
        .await?;
    let place = Scope {
        tenant: e.tenant.clone(),
        chat: 0,
    };
    let changed = Ads {
        official: "https://t.me/other".into(),
        official_label: "別人改的".into(),
        ..Default::default()
    };
    e.db.put_settings(&place, "ads", &changed).await?;
    let error = e.handle(&text(10, OWNER, "新名稱"), AT).await.unwrap_err();
    assert_eq!(refused(error), "廣告內容剛被修改，請重新開啟 /ads 再操作。");
    assert_eq!(ads::load(&e.db, &e.tenant).await?, changed);
    // A malformed stored name is left out: the default shows instead.
    for (label, shown_as) in [
        ("兩\n行", "幫助頻道"),
        (&*"長".repeat(25), "幫助頻道"),
        ("  前後空白 ", "前後空白"),
    ] {
        let home = Home::from_ads(&Ads {
            official: "https://t.me/help".into(),
            official_label: label.into(),
            ..Default::default()
        });
        let rows = home::rows("zh-TW", OTHER, &home);
        assert!(
            rows[3][0]["text"].as_str().unwrap().ends_with(shown_as),
            "{label}"
        );
    }
    // The parser alone: 「-」 is the default, one line of 1 to 24.
    assert_eq!(ads::parse_label(" - ")?, "");
    assert_eq!(ads::parse_label(" 公告 ")?, "公告");
    assert!(ads::parse_label("").is_err());
    Ok(())
}

#[tokio::test]
async fn owner_commands_and_help_follow_the_owners_language() -> Result<()> {
    // 09-29 (F290): the two descriptions in the owners' command menu were
    // Traditional for everyone; /help now lists /ads and /ai for owners only.
    let (e, api) = setup().await?;
    // Preferences attach to a saved user; the first message creates the row.
    e.handle(&text(1, OWNER, "/start"), AT).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    ads::register_owner_commands(&e).await;
    let calls = api.calls.lock().unwrap().clone();
    let set = calls
        .iter()
        .find(|(m, _)| m == "setMyCommands")
        .map(|(_, b)| b.clone())
        .unwrap();
    assert_eq!(
        set["commands"],
        json!([
            {"command":"start","description":"开始使用"},
            {"command":"manage","description":"管理面板"},
            {"command":"help","description":"指令说明"},
            {"command":"id","description":"查看编号"},
            {"command":"cancel","description":"取消输入"},
            {"command":"ads","description":"广告管理（业主）"},
            {"command":"ai","description":"AI 服务（业主）"},
            {"command":"trc20","description":"付费克隆收款（业主）"},
            {"command":"admins","description":"授权名单（业主）"},
            {"command":"broadcast","description":"广播给启用人（业主）"},
            {"command":"amnesty","description":"解除：全群解封、解禁言（业主）"}
        ])
    );
    let help = |effects: Vec<Effect>| -> String {
        effects
            .iter()
            .filter_map(|x| x.body["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let owner = help(e.handle(&text(2, OWNER, "/help"), AT).await?);
    assert!(
        owner.contains("/ads") && owner.contains("/ai") && owner.contains("/trc20"),
        "{owner}"
    );
    assert!(
        owner.contains("/id") && owner.contains("/language"),
        "{owner}"
    );
    let other = help(e.handle(&text(3, OTHER, "/help"), AT).await?);
    assert!(
        !other.contains("/ads") && !other.contains("/trc20"),
        "{other}"
    );
    // In a group the owner gets everyone's /help: listing /ads and /ai there
    // would tell the members who owns the bot.
    let group: Update = serde_json::from_value(json!({"update_id":4,"message":{"message_id":4,
        "date":AT,"chat":{"id":-1001,"type":"supergroup"},"from":{"id":OWNER,"first_name":"O"},
        "text":"/help"}}))?;
    let shown = help(e.handle(&group, AT).await?);
    assert!(shown.contains("/id"), "{shown}");
    assert!(!shown.contains("/ads"), "{shown}");
    Ok(())
}

// ---- 09-29 細節修正二 (AD 步驟發現：網址要有主機名稱) ----------------------

#[test]
fn links_need_a_host_and_malformed_stored_ones_stay_off_the_start_screen() {
    for (url, ok) in [
        ("https://example.com", true),
        ("https://example.com/path?a=1&b=2", true),
        ("https://t.me/help", true),
        ("tg://resolve?domain=help", true),
        ("https://", false),
        ("https://x", false),
        ("https://a..b", false),
        ("https://.com", false),
        ("tg://", false),
        ("http://example.com", false),
        ("https://exa mple.com", false),
    ] {
        assert_eq!(ads::is_link(url), ok, "{url}");
    }
    assert!(!ads::is_ad_link("tg://user?id=5"));
    // Typed: refused, and why, in the reader's language.
    for error in [
        ads::parse_official("https://").unwrap_err(),
        ads::parse_official("https://x").unwrap_err(),
    ] {
        assert_eq!(
            error.to_string(),
            "網址不完整：https:// 後面要有網域，例如 https://example.com。"
        );
        assert!(
            error_text(&error, "en")
                .unwrap_or_default()
                .contains("must be followed by a domain")
        );
    }
    assert!(
        ads::parse_official("ftp://x.y")
            .unwrap_err()
            .to_string()
            .contains("開頭")
    );
    // Stored before: left off the start screen, which then still sends.
    let home = Home::from_ads(&Ads {
        sponsors: vec![
            ads::Sponsor {
                text: "壞的".into(),
                url: "https://".into(),
            },
            ads::Sponsor {
                text: "好的".into(),
                url: "https://ok.example".into(),
            },
        ],
        official: "https://".into(),
        ..Default::default()
    });
    assert_eq!(
        home.sponsors,
        vec![("好的".to_owned(), "https://ok.example".to_owned())]
    );
    assert!(home.official.is_none());
}

#[tokio::test]
async fn the_default_menus_are_registered_by_kind_of_chat() -> Result<()> {
    // 10-01 (the 業主: 「加一下启动命令」): private chats, groups, and the
    // groups' administrators, in the default language and in English.
    let (e, api) = setup().await?;
    gouer::bot::groupcmds::register_default_commands(&e).await;
    let calls = api.calls.lock().unwrap().clone();
    let set: Vec<&Value> = calls
        .iter()
        .filter(|(m, _)| m == "setMyCommands")
        .map(|(_, b)| b)
        .collect();
    assert_eq!(set.len(), 6);
    let names = |body: &Value| -> Vec<String> {
        body["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["command"].as_str().unwrap().to_owned())
            .collect()
    };
    let menu = |kind: &str, english: bool| {
        set.iter()
            .find(|b| b["scope"]["type"] == kind && (b["language_code"] == "en") == english)
            .map(|b| names(b))
            .unwrap()
    };
    assert_eq!(
        menu("all_private_chats", false),
        ["start", "manage", "help", "id", "cancel"]
    );
    // Members see what members use; the administrators also the rest.
    let members = menu("all_group_chats", false);
    assert!(members.contains(&"sign".to_owned()));
    for command in ["ban", "mute", "kick", "reaction", "addadmin", "manage"] {
        assert!(!members.contains(&command.to_owned()), "{command}");
    }
    let administrators = menu("all_chat_administrators", true);
    for command in [
        "sign", "ban", "mute", "reaction", "addadmin", "deladmin", "bind", "manage",
    ] {
        assert!(administrators.contains(&command.to_owned()), "{command}");
    }
    Ok(())
}

/// The start screen among the effects when it is headed by a picture.
fn pictured<'a>(effects: &'a [Effect], method: &str) -> &'a Effect {
    effects
        .iter()
        .find(|x| x.method == method)
        .unwrap_or_else(|| panic!("no {method}: {effects:?}"))
}

/// 首頁文案 (10-04, the 業主: 首頁那段話要能改來放文字廣告，要能放圖片、能 @):
/// the owners set the start screen's text and its picture apart in /ads; the
/// text keeps its formatting and places its reader, the sponsors still
/// follow, and either left unset is as built in.
#[tokio::test]
async fn the_owners_set_the_start_screens_text_and_picture_apart() -> Result<()> {
    let (e, _) = setup().await?;
    // The built-in screen, to come back to.
    let built_in = e.handle(&click(1, OTHER, "home"), AT).await?;
    let built_in = screen(&built_in).clone();
    assert!(
        built_in.body["text"]
            .as_str()
            .unwrap()
            .starts_with("嗨，<a href=\"tg://user?id=3\">O</a>！\n@test_bot "),
        "{built_in:?}"
    );
    assert_eq!(built_in.body["parse_mode"], "HTML");
    let page = e.handle(&text(2, OWNER, "/ads"), AT).await?;
    assert!(
        shown(&page).contains("按鈕名稱: 幫助頻道（預設）\n首頁文字: 預設\n首頁圖片: 未設定"),
        "{}",
        shown(&page)
    );
    assert_eq!(labels(&page)[3], ["📝 首頁文字", "🖼 首頁圖片"]);
    short_callbacks(&page);
    // The text's prompt: what is set, the reader's words, the built-in text
    // to copy and change.
    let prompt = e
        .handle(&click(3, OWNER, &press(&page, "📝 首頁文字")), AT)
        .await?;
    let asked = shown(&prompt);
    assert!(asked.contains("目前的首頁文字: 預設"), "{asked}");
    assert!(
        asked.contains("{AT}") && asked.contains("{MENTION}") && asked.contains("{NAME}"),
        "{asked}"
    );
    assert!(
        asked.contains(
            "<code>嗨，{MENTION}！\n@test_bot 能幫你便捷安全地管理頻道和群組。\n\n請把我加入頻道或群組，並設為管理員！</code>"
        ),
        "{asked}"
    );
    // The owner's text with its formatting: a bold 嗨, an @name.
    let page = e
        .handle(
            &say(
                4,
                OWNER,
                json!({"text":"嗨 {MENTION}！請找 @boss_ad","entities":[
                    {"type":"bold","offset":0,"length":1},
                    {"type":"mention","offset":15,"length":8}]}),
            ),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（23 字）\n首頁圖片: 未設定"),
        "{}",
        shown(&page)
    );
    // Everyone's start screen is that text: the reader in place and
    // mentioned, the formatting moved with the words, the rows as they were.
    let home = e.handle(&click(5, OTHER, "home"), AT).await?;
    let menu = screen(&home);
    assert_eq!(menu.method, "editMessageText");
    assert_eq!(menu.body["text"], "嗨 O！請找 @boss_ad");
    assert!(menu.body.get("parse_mode").is_none());
    let entities = menu.body["entities"].as_array().unwrap();
    assert_eq!(entities.len(), 3, "{entities:?}");
    assert_eq!(entities[0], json!({"type":"bold","offset":0,"length":1}));
    assert_eq!(entities[1], json!({"type":"mention","offset":7,"length":8}));
    assert_eq!(
        (
            &entities[2]["type"],
            &entities[2]["offset"],
            &entities[2]["length"],
            &entities[2]["user"]["id"]
        ),
        (&json!("text_mention"), &json!(2), &json!(1), &json!(OTHER))
    );
    assert_eq!(menu.body["link_preview_options"]["is_disabled"], true);
    assert_eq!(menu.body["reply_markup"], built_in.body["reply_markup"]);
    // The sponsors follow it as links (a query string as it is written).
    let page = e.handle(&text(6, OWNER, "/ads"), AT).await?;
    e.handle(&click(7, OWNER, &press(&page, "⊕ 新增贊助商")), AT)
        .await?;
    let page = e
        .handle(
            &text(8, OWNER, "某某交易所 | https://example.com/?a=1&b=2"),
            AT,
        )
        .await?;
    let with_sponsor = "嗨 O！請找 @boss_ad\n\n我們的贊助商：\n🏅 某某交易所";
    let home = e.handle(&click(9, OTHER, "home"), AT).await?;
    let menu = screen(&home);
    assert_eq!(menu.body["text"], with_sponsor);
    let entities = menu.body["entities"].as_array().unwrap();
    assert_eq!(entities.len(), 4);
    assert_eq!(
        entities[3],
        json!({"type":"text_link","offset":28,"length":5,"url":"https://example.com/?a=1&b=2"})
    );
    // The link stands on the sponsor's name, counted as the platform counts.
    let units: Vec<u16> = with_sponsor.encode_utf16().collect();
    assert_eq!(String::from_utf16(&units[28..33])?, "某某交易所");
    // The picture, on its own: the text stays.
    let prompt = e
        .handle(&click(10, OWNER, &press(&page, "🖼 首頁圖片")), AT)
        .await?;
    assert!(
        shown(&prompt).contains("目前的首頁圖片: 未設定"),
        "{}",
        shown(&prompt)
    );
    let page = e
        .handle(
            &say(
                11,
                OWNER,
                json!({"photo":[{"file_id":"small"},{"file_id":"big"}]}),
            ),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（23 字）\n首頁圖片: 已設定（圖片）"),
        "{}",
        shown(&page)
    );
    let home = e.handle(&click(12, OTHER, "home"), AT).await?;
    let picture = pictured(&home, "sendPhoto");
    assert_eq!(picture.body["chat_id"], OTHER);
    assert_eq!(picture.body["photo"], "big");
    assert_eq!(picture.body["caption"], with_sponsor);
    assert_eq!(picture.body["caption_entities"], json!(entities));
    assert!(picture.body.get("text").is_none());
    assert!(picture.body.get("parse_mode").is_none());
    assert_eq!(picture.body["reply_markup"], built_in.body["reply_markup"]);
    // It is the chat's screen, sent anew: the platform cannot turn the text
    // menu the click came from into a picture.
    assert_eq!(picture.body["_after_send"]["screen"], true);
    assert!(picture.body.get("message_id").is_none());
    assert!(picture.body.get("_ui").is_none());
    assert!(home.iter().all(|x| x.method != "editMessageText"));
    // A picture sent with a caption: the caption becomes the text.
    e.handle(&click(13, OWNER, &press(&page, "🖼 首頁圖片")), AT)
        .await?;
    let page = e
        .handle(
            &say(
                14,
                OWNER,
                json!({"video":{"file_id":"clip"},"caption":"看片 {NAME}",
                    "caption_entities":[{"type":"italic","offset":0,"length":2}]}),
            ),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（9 字）\n首頁圖片: 已設定（影片）"),
        "{}",
        shown(&page)
    );
    let home = e.handle(&click(15, OTHER, "home"), AT).await?;
    let clip = pictured(&home, "sendVideo");
    assert_eq!(clip.body["video"], "clip");
    assert_eq!(
        clip.body["caption"],
        "看片 O\n\n我們的贊助商：\n🏅 某某交易所"
    );
    assert_eq!(
        clip.body["caption_entities"][0],
        json!({"type":"italic","offset":0,"length":2})
    );
    // The text's prompt now quotes what is set; 「-」 is the built-in
    // greeting again, under the picture that stays.
    let prompt = e
        .handle(&click(16, OWNER, &press(&page, "📝 首頁文字")), AT)
        .await?;
    assert!(
        shown(&prompt).contains("目前的首頁文字:\n<blockquote>看片 {NAME}</blockquote>"),
        "{}",
        shown(&prompt)
    );
    let page = e.handle(&text(17, OWNER, "-"), AT).await?;
    assert!(
        shown(&page).contains("首頁文字: 預設\n首頁圖片: 已設定（影片）"),
        "{}",
        shown(&page)
    );
    let home = e.handle(&click(18, OTHER, "home"), AT).await?;
    let clip = pictured(&home, "sendVideo");
    let caption = clip.body["caption"].as_str().unwrap();
    assert!(
        caption.starts_with("嗨，<a href=\"tg://user?id=3\">O</a>！\n@test_bot ")
            && caption.contains(
                "我們的贊助商：\n🏅 <a href=\"https://example.com/?a=1&amp;b=2\">某某交易所</a>"
            ),
        "{caption}"
    );
    assert_eq!(clip.body["parse_mode"], "HTML");
    assert!(clip.body.get("caption_entities").is_none());
    // 「-」 at the picture: the start screen is a text menu again, edited in
    // place, and nothing of 首頁文案 stays in what is stored.
    e.handle(&click(19, OWNER, &press(&page, "🖼 首頁圖片")), AT)
        .await?;
    let page = e.handle(&text(20, OWNER, "-"), AT).await?;
    assert!(
        shown(&page).contains("首頁文字: 預設\n首頁圖片: 未設定"),
        "{}",
        shown(&page)
    );
    let home = e.handle(&click(21, OTHER, "home"), AT).await?;
    let menu = screen(&home);
    assert_eq!(menu.method, "editMessageText");
    assert_eq!(menu.body["text"], caption);
    assert_eq!(menu.body["parse_mode"], "HTML");
    let stored: Value =
        e.db.settings(
            &Scope {
                tenant: e.tenant.clone(),
                chat: 0,
            },
            "ads",
        )
        .await?;
    assert!(stored.get("home").is_none(), "{stored}");
    assert_eq!(stored["sponsors"].as_array().unwrap().len(), 1);
    // Each change is audited under the owner by what it changed.
    let changes: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT action FROM audit_log WHERE tenant=? AND user_id=? AND action LIKE 'ads_home_%' ORDER BY created_at,action",
    ))
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(
        (
            changes.iter().filter(|a| *a == "ads_home_text").count(),
            changes.iter().filter(|a| *a == "ads_home_media").count()
        ),
        (2, 3)
    );
    Ok(())
}

#[tokio::test]
async fn a_start_screen_text_or_picture_that_does_not_fit_is_refused() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&text(1, OWNER, "/ads"), AT).await?;
    // The text's row takes text alone, not blank, up to 3000 with no picture.
    e.handle(&click(2, OWNER, &press(&page, "📝 首頁文字")), AT)
        .await?;
    for (id, message, reason) in [
        (
            3,
            json!({"photo":[{"file_id":"p"}],"caption":"圖說"}),
            "首頁文字只能是文字訊息；圖片請用「首頁圖片」。",
        ),
        (
            4,
            json!({"text":"   "}),
            "首頁文字不能是空白；傳「-」恢復預設文字。",
        ),
        (
            5,
            json!({"text":"字".repeat(3001)}),
            "首頁文字太長：最多 3000 字。",
        ),
    ] {
        let error = e.handle(&say(id, OWNER, message), AT).await.unwrap_err();
        assert_eq!(refused(error), reason);
    }
    assert!(ads::load(&e.db, &e.tenant).await?.home.is_empty());
    // The input stays open after a refusal: 3000 fits.
    let page = e.handle(&text(6, OWNER, &"字".repeat(3000)), AT).await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（3000 字）"),
        "{}",
        shown(&page)
    );
    // A picture cannot go over a text that long.
    e.handle(&click(7, OWNER, &press(&page, "🖼 首頁圖片")), AT)
        .await?;
    let error = e
        .handle(&say(8, OWNER, json!({"photo":[{"file_id":"p"}]})), AT)
        .await
        .unwrap_err();
    assert_eq!(
        refused(error),
        "目前的首頁文字超過 600 字，帶圖片時放不下；請先把首頁文字改短。"
    );
    // Only a photo, a video or a GIF is a picture.
    for (id, message) in [
        (9, json!({"sticker":{"file_id":"s"}})),
        (10, json!({"document":{"file_id":"d"}})),
        (11, json!({"text":"https://example.com/a.jpg"})),
    ] {
        let error = e.handle(&say(id, OWNER, message), AT).await.unwrap_err();
        assert_eq!(
            refused(error),
            "首頁圖片請傳送一張圖片、影片或動圖；傳「-」移除。"
        );
    }
    assert!(ads::load(&e.db, &e.tenant).await?.home.media().is_none());
    // A GIF (which carries its file too) with a short caption: the caption
    // takes the long text's place, so the picture fits.
    let page = e
        .handle(
            &say(
                12,
                OWNER,
                json!({"animation":{"file_id":"gif"},"document":{"file_id":"gif-file"},"caption":"短文"}),
            ),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（2 字）\n首頁圖片: 已設定（動圖）"),
        "{}",
        shown(&page)
    );
    let stored = ads::load(&e.db, &e.tenant).await?.home;
    assert_eq!(stored.media(), Some(("animation", "gif")));
    let home = e.handle(&click(13, OTHER, "home"), AT).await?;
    assert_eq!(pictured(&home, "sendAnimation").body["animation"], "gif");
    // Under a picture the text may be 600 at most, typed or as a caption.
    e.handle(&click(14, OWNER, &press(&page, "📝 首頁文字")), AT)
        .await?;
    let too_long =
        "首頁文字太長：帶圖片時最多 600 字；請改短，或先移除首頁圖片（不帶圖片最多 3000 字）。";
    let error = e
        .handle(&text(15, OWNER, &"字".repeat(601)), AT)
        .await
        .unwrap_err();
    assert_eq!(refused(error), too_long);
    let page = e.handle(&text(16, OWNER, &"字".repeat(600)), AT).await?;
    assert!(
        shown(&page).contains("首頁文字: 自訂（600 字）"),
        "{}",
        shown(&page)
    );
    e.handle(&click(17, OWNER, &press(&page, "🖼 首頁圖片")), AT)
        .await?;
    let error = e
        .handle(
            &say(
                18,
                OWNER,
                json!({"photo":[{"file_id":"p"}],"caption":"字".repeat(601)}),
            ),
            AT,
        )
        .await
        .unwrap_err();
    assert_eq!(refused(error), too_long);
    assert_eq!(
        ads::load(&e.db, &e.tenant).await?.home.media(),
        Some(("animation", "gif")),
        "a refused picture changes nothing"
    );
    // The refusals read in each language.
    for (language, said) in [
        ("zh-CN", "首页文字太长：最多 3000 字。"),
        ("en", "The start text is too long: up to 3000 characters."),
    ] {
        assert_eq!(
            error_text(&anyhow::anyhow!("首頁文字太長：最多 3000 字。"), language).as_deref(),
            Some(said)
        );
    }
    // Someone else can set neither.
    for label in ["📝 首頁文字", "🖼 首頁圖片"] {
        let error = e
            .handle(&click(19, OTHER, &press(&page, label)), AT)
            .await
            .unwrap_err();
        assert_eq!(refused(error), "此指令只限業主使用。");
    }
    Ok(())
}

/// What is stored that cannot be shown as written is left out, and the
/// built-in greeting stands in: the start screen always comes.
#[test]
fn a_start_screen_text_that_cannot_be_shown_falls_back_to_the_built_in_one() {
    let reader = User {
        id: 7,
        first_name: "兔子".repeat(10),
        ..Default::default()
    };
    let built_in = |home: &Home| home::greeting("zh-CN", 7, &reader.first_name, "demo_bot", home);
    // Ads saved before 首頁文案 read as they did, and store as they did.
    let before: Ads =
        serde_json::from_value(json!({"sponsors":[],"official":"https://t.me/help"})).unwrap();
    assert!(before.home.is_empty());
    assert!(serde_json::to_value(&before).unwrap().get("home").is_none());
    let plain = Home::from_ads(&before);
    assert!(plain.text.is_none() && plain.media.is_none());
    let shown = home::screen(7, "zh-CN", &reader, "demo_bot", &plain);
    assert_eq!(shown.method, "sendMessage");
    assert_eq!(shown.body["text"], built_in(&plain));
    assert_eq!(shown.body["parse_mode"], "HTML");
    assert_eq!(shown.body["link_preview_options"]["is_disabled"], true);
    // The reader's name makes the text too long for a message: built in.
    let long = Home::from_ads(&Ads {
        home: HomeText {
            text: "{NAME}".repeat(500),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(long.text.is_some());
    let shown = home::screen(7, "zh-CN", &reader, "demo_bot", &long);
    assert_eq!(shown.body["text"], built_in(&long));
    assert_eq!(shown.body["parse_mode"], "HTML");
    assert!(shown.body.get("entities").is_none());
    // A text stored past what fits under the picture is left out; the
    // picture still heads the built-in greeting.
    let over = Home::from_ads(&Ads {
        home: HomeText {
            text: "字".repeat(601),
            media_kind: "photo".into(),
            file_id: "pic".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(over.text.is_none());
    let shown = home::screen(7, "zh-CN", &reader, "demo_bot", &over);
    assert_eq!(shown.method, "sendPhoto");
    assert_eq!(shown.body["photo"], "pic");
    assert_eq!(shown.body["caption"], built_in(&over));
    assert_eq!(shown.body["parse_mode"], "HTML");
    // A kind that shows no caption is no picture at all.
    let sticker = Home::from_ads(&Ads {
        home: HomeText {
            media_kind: "sticker".into(),
            file_id: "s".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(sticker.media.is_none());
    assert_eq!(
        home::screen(7, "zh-CN", &reader, "demo_bot", &sticker).method,
        "sendMessage"
    );
    // The sponsors no longer fit under the owners' text: it goes out
    // without them rather than not at all.
    let sponsored = Home::from_ads(&Ads {
        sponsors: vec![ads::Sponsor {
            text: "赞".repeat(60),
            url: "https://a.example".into(),
        }],
        home: HomeText {
            text: "字".repeat(600),
            media_kind: "photo".into(),
            file_id: "pic".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let shown = home::screen(7, "zh-CN", &reader, "demo_bot", &sponsored);
    assert!(
        shown.body["caption"]
            .as_str()
            .unwrap()
            .contains("我们的赞助商")
    );
    let crowded = Home::from_ads(&Ads {
        sponsors: (0..5)
            .map(|_| ads::Sponsor {
                text: "赞".repeat(60),
                url: "https://a.example".into(),
            })
            .collect(),
        // 600 as stored; 698 once the reader's 20-character name stands in
        // its seven places, which leaves no room for five sponsors (329).
        home: HomeText {
            text: format!("{}{}", "字".repeat(558), "{NAME}".repeat(7)),
            media_kind: "photo".into(),
            file_id: "pic".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(crowded.text.is_some());
    let shown = home::screen(7, "zh-CN", &reader, "demo_bot", &crowded);
    let caption = shown.body["caption"].as_str().unwrap();
    assert_eq!(caption.encode_utf16().count(), 698);
    assert!(caption.starts_with("字") && caption.ends_with("兔子"));
    assert!(!caption.contains("赞助商"), "{caption}");
    assert!(shown.body.get("parse_mode").is_none());
    // A reader with no name on record is 「你」, as in the built-in greeting.
    let nameless = User {
        id: 8,
        ..Default::default()
    };
    let greeted = Home::from_ads(&Ads {
        home: HomeText {
            text: "嗨 {MENTION}".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let shown = home::screen(8, "zh-CN", &nameless, "demo_bot", &greeted);
    assert_eq!(shown.body["text"], "嗨 你");
    assert_eq!(shown.body["entities"][0]["length"], 1);
    // The built-in text as the owners would write it.
    assert_eq!(
        home::template("zh-CN", "example_bot"),
        "嗨，{MENTION}！\n@example_bot 能帮你便捷安全地管理频道和群组。\n\n请把我加入频道或群组，并设为管理员！"
    );
}

/// A start screen headed by a picture is the chat's one screen as a text
/// menu is (D6): the menu it replaces goes when it lands, and it goes when
/// the next page lands.
#[tokio::test]
async fn a_pictured_start_screen_replaces_the_menu_and_is_replaced() -> Result<()> {
    let (e, api) = setup().await?;
    let deliver = |update: Update| {
        let e = e.clone();
        async move {
            e.db.receive(&e.tenant, &update).await?;
            let effects = e.handle(&update, AT).await?;
            e.db.complete_update(&e.tenant, update.update_id, &effects)
                .await?;
            while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
                execute_job_at(&e, &job, AT).await?;
            }
            anyhow::Ok(effects)
        }
    };
    // A click on the bot's message `id`, a text menu or a pictured one.
    let from = |update: i64, id: i64, data: &str, pictured: bool| -> Update {
        let mut source = json!({"message_id":id,"date":AT,"chat":{"id":OTHER,"type":"private"},
            "from":{"id":BOT,"is_bot":true}});
        if pictured {
            source["photo"] = json!([{"file_id":"pic"}]);
            source["caption"] = json!("首頁");
        } else {
            source["text"] = json!("menu");
        }
        serde_json::from_value(json!({"update_id":update,"callback_query":{
            "id":format!("cb{update}"),"from":{"id":OTHER,"first_name":"O"},"data":data,
            "message":source}}))
        .unwrap()
    };
    let deleted = |api: &Api| -> Vec<i64> {
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m.starts_with("deleteMessage"))
            .flat_map(|(_, b)| {
                b["message_ids"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                    .unwrap_or_else(|| b["message_id"].as_i64().into_iter().collect())
            })
            .collect()
    };
    let sent = |api: &Api, method: &str| -> Vec<Value> {
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    };
    // /start: the built-in screen, message 500 (the command itself goes).
    deliver(text(1, OTHER, "/start")).await?;
    assert_eq!(sent(&api, "sendMessage").len(), 1);
    assert_eq!(deleted(&api), [1]);
    // The owners put a picture on the start screen.
    e.db.put_settings(
        &Scope {
            tenant: e.tenant.clone(),
            chat: 0,
        },
        "ads",
        &Ads {
            home: HomeText {
                text: "歡迎 {AT}".into(),
                media_kind: "photo".into(),
                file_id: "pic".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;
    // Back to the start screen from a text page of that menu: the picture is
    // sent anew (501), with no private keys left on it, and the menu goes.
    deliver(from(2, 500, "home", false)).await?;
    let pictures = sent(&api, "sendPhoto");
    assert_eq!(pictures.len(), 1);
    assert_eq!(pictures[0]["chat_id"], OTHER);
    assert_eq!(pictures[0]["photo"], "pic");
    assert_eq!(pictures[0]["caption"], "歡迎 O");
    assert_eq!(pictures[0]["caption_entities"][0]["type"], "text_mention");
    assert!(
        pictures[0]
            .as_object()
            .unwrap()
            .keys()
            .all(|key| !key.starts_with('_')),
        "{}",
        pictures[0]
    );
    assert!(sent(&api, "editMessageText").is_empty());
    assert_eq!(deleted(&api), [1, 500]);
    // A page opened from the pictured screen is a new text menu (502), and
    // the picture goes.
    deliver(from(3, 501, "languages", true)).await?;
    assert_eq!(sent(&api, "sendMessage").len(), 2);
    assert!(sent(&api, "editMessageText").is_empty());
    assert_eq!(deleted(&api), [1, 500, 501]);
    // From there on pages are edited in place again.
    deliver(from(4, 502, "timezones", false)).await?;
    assert_eq!(sent(&api, "editMessageText").len(), 1);
    assert_eq!(deleted(&api), [1, 500, 501]);
    Ok(())
}
