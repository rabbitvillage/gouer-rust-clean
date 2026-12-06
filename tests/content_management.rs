use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        editor::{parse_date, parse_schedule},
        engine::Engine,
    },
    content::{library, message::Content, schedule::Schedule},
    db::Database,
    model::{Effect, Update},
    runtime::{execute_job, schedule_once},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
const AT: i64 = 1_800_000_000;
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => {
                if matches!(body["user_id"].as_i64(), Some(1 | 2 | 99)) {
                    json!({"status":"creator"})
                } else {
                    json!({"status":"member"})
                }
            }
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"Test"}),
            _ => json!({"message_id":123}),
        })
    }
    async fn upload(
        &self,
        method: &str,
        _field: &str,
        _bytes: Vec<u8>,
        _filename: &str,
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
    Ok((
        Engine {
            db,
            api: api.clone(),
            tenant: uuid::Uuid::new_v4().simple().to_string(),
            bot_id: 99,
            username: "test_bot".into(),
            access: gouer::access::Access::all(),
            identity: None,
            gate: Arc::default(),
            lookups: Arc::default(),
            ai: Arc::default(),
        },
        api,
    ))
}
fn cb(data: &str, user: i64, request: &str) -> Update {
    serde_json::from_value(json!({"update_id":1,"callback_query":{"id":request,"data":data,"from":{"id":user,"first_name":"Tester"},"message":{"message_id":1,"date":AT,"chat":{"id":user,"type":"private"},"text":"menu"}}})).unwrap()
}
fn input(user: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,"date":AT,"chat":{"id":user,"type":"private"},"from":{"id":user,"first_name":"Tester"},"text":text}})).unwrap()
}
fn callback_from(effects: &[Effect], suffix: &str) -> String {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|r| r.as_array().into_iter().flatten())
        .filter_map(|b| b["callback_data"].as_str())
        .find(|s| s.ends_with(suffix))
        .unwrap()
        .into()
}
/// 新增 on a chat's keyword list, then the new reply's page: since 10-04
/// 新增 adds a row and keeps the list (as a scheduled post's does), and the
/// reply's page opens from its row.
async fn new_keyword(e: &Engine, chat: i64, user: i64, request: &str) -> Result<Vec<Effect>> {
    let list = e
        .handle(&cb(&format!("new:kw:{chat}"), user, request), AT)
        .await?;
    let open = callbacks(&list)
        .into_iter()
        .rfind(|c| c.ends_with(":0:view"))
        .expect("the new reply's row");
    e.handle(&cb(&open, user, &format!("{request}-open")), AT)
        .await
}
#[tokio::test]
async fn all_content_previews_return_to_the_editor_without_changing_saved_content() -> Result<()> {
    let (e, _) = setup().await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 1, language, "Asia/Taipei")
            .await?;
        for kind in ["kw", "ann", "mat", "lot"] {
            let chat = if kind == "mat" { 1 } else { -1001 };
            let record = library::create(
                &e.db,
                &e.scope(chat),
                kind,
                1,
                &format!("{language}-{kind}"),
                AT,
            )
            .await?;
            let mut body = record.body.clone();
            body["title"] = json!("Preview");
            if kind != "lot" {
                body["content"] = serde_json::to_value(Content {
                    text: "Preview text".into(),
                    buttons: vec![vec![
                        json!({"text":"Existing link","url":"https://example.org"}),
                    ]],
                    ..Default::default()
                })?;
            }
            let record = library::save(&e.db, &record, body, "draft", 1, AT).await?;
            for destination in [1, -1001] {
                let mut update = cb(
                    &format!("ed:{}:{}:preview", record.id, record.revision),
                    1,
                    "preview",
                );
                let source = update
                    .callback_query
                    .as_mut()
                    .unwrap()
                    .message
                    .as_mut()
                    .unwrap();
                source.chat.id = destination;
                source.chat.kind = if destination < 0 {
                    "supergroup"
                } else {
                    "private"
                }
                .into();
                source.from = Some(gouer::model::User {
                    id: 99,
                    is_bot: true,
                    ..Default::default()
                });
                let effects = e.handle(&update, AT).await?;
                let preview = effects.iter().find(|x| x.method == "sendMessage").unwrap();
                // Previews open in the actor's private chat even from a group menu.
                assert_eq!(preview.body["chat_id"], 1);
                let _ = destination;
                if kind != "lot" {
                    assert_eq!(
                        preview.body["reply_markup"]["inline_keyboard"][0][0]["url"],
                        "https://example.org"
                    );
                } else {
                    assert!(
                        !preview.body["reply_markup"]
                            .to_string()
                            .contains("lottery:")
                    );
                }
                let back = callback_from(&effects, ":view");
                update.callback_query.as_mut().unwrap().data = back;
                let returned = e.handle(&update, AT).await?;
                // Returning from a group-triggered preview opens the editor
                // privately; from the private preview it edits in place.
                let panel = if destination == 1 {
                    let panel = returned
                        .iter()
                        .find(|x| x.method == "editMessageText")
                        .unwrap();
                    assert_eq!(panel.body["message_id"], 1);
                    panel
                } else {
                    returned.iter().find(|x| x.method == "sendMessage").unwrap()
                };
                assert_eq!(panel.body["chat_id"], 1);
                assert_eq!(
                    callback_from(&returned, ":0"),
                    format!("lib:{kind}:{chat}:0")
                );
                assert_eq!(
                    library::get(&e.db, &e.tenant, &record.id).await?.body,
                    record.body
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn keyword_editor_creates_previews_activates_and_handles_group_messages() -> Result<()> {
    let (e, _) = setup().await?;
    let menu = new_keyword(&e, -1001, 1, "create").await?;
    // The text has its own row since 10-03 (the media another).
    let content_cb = callback_from(&menu, ":text");
    e.handle(&cb(&content_cb, 1, "content"), AT).await?;
    let panel = e.handle(&input(1, "Welcome to our group"), AT).await?;
    let keywords = callback_from(&panel, ":keywords");
    e.handle(&cb(&keywords, 1, "keywords"), AT).await?;
    let panel = e.handle(&input(1, "hello\n你好"), AT).await?;
    let preview = e
        .handle(&cb(&callback_from(&panel, ":preview"), 1, "preview"), AT)
        .await?;
    assert!(
        preview
            .iter()
            .any(|v| v.body["chat_id"] == 1 && v.body["text"] == "Welcome to our group")
    );
    // 10-03 (the 業主): the page is laid out as a scheduled post's is.
    let labels: Vec<Vec<String>> = panel
        .iter()
        .rev()
        .find_map(|e| e.body["reply_markup"]["inline_keyboard"].as_array())
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|b| b["text"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        labels,
        [
            vec!["✏️ 編輯名稱"],
            vec!["🔑 修改關鍵詞（2）"],
            vec!["狀態:", "開啟", "✅ 關閉"],
            vec!["完全相符:", "✅ 是", "否"],
            vec!["區分大小寫:", "是", "✅ 否"],
            vec!["📝 修改文本", "📷 修改媒體"],
            vec!["🔘 修改按鈕", "👁 預覽消息"],
            vec!["🗑 封存項目"],
            vec!["« 返回"],
        ]
    );
    // 否 on 完全相符 unticks it, 是 ticks it again; 開啟 switches the reply on.
    let panel = e
        .handle(&cb(&callback_from(&panel, ":exact:no"), 1, "contains"), AT)
        .await?;
    let panel = e
        .handle(&cb(&callback_from(&panel, ":exact:yes"), 1, "exact"), AT)
        .await?;
    let panel = e
        .handle(&cb(&callback_from(&panel, ":on"), 1, "on"), AT)
        .await?;
    let shown = panel
        .iter()
        .rev()
        .find_map(|e| e.body["text"].as_str().filter(|t| t.contains("關鍵詞")))
        .unwrap();
    assert!(
        shown.contains("狀態: ✅ 開啟")
            && shown.contains("關鍵詞: hello、你好")
            && shown.contains("比對方式: 完全相符")
            && shown.contains("文本內容: ✅")
            && shown.contains("媒體圖片: ❌"),
        "{shown}"
    );
    let update = serde_json::from_value(
        json!({"update_id":3,"message":{"message_id":3,"date":AT,"chat":{"id":-1001,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":"hello"}}),
    )?;
    let reply = e.handle(&update, AT).await?;
    assert!(
        reply
            .iter()
            .any(|v| v.body["chat_id"] == -1001 && v.body["text"] == "Welcome to our group")
    );
    assert!(library::keywords(&e.db, &e.scope(-1002)).await?.is_empty());
    Ok(())
}
fn photo(user: i64, file: &str) -> Update {
    serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,"date":AT,"chat":{"id":user,"type":"private"},"from":{"id":user,"first_name":"Tester"},"photo":[{"file_id":file}]}})).unwrap()
}
fn callbacks(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|r| r.as_array().into_iter().flatten())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
#[tokio::test]
async fn a_keyword_replys_text_and_media_are_edited_apart() -> Result<()> {
    // 10-03 (the owner: 關鍵詞回覆的文字和圖片也要分開上傳，方便單獨修改):
    // a row each, as a scheduled post has, and none that replaces both.
    let (e, _) = setup().await?;
    let menu = new_keyword(&e, -1001, 1, "create").await?;
    let rows = callbacks(&menu);
    assert!(rows.iter().any(|c| c.ends_with(":text")));
    assert!(rows.iter().any(|c| c.ends_with(":media")));
    assert!(!rows.iter().any(|c| c.ends_with(":content")));
    let saved = |panel: &[Effect]| {
        let id = callback_from(panel, ":text")
            .split(':')
            .nth(1)
            .unwrap()
            .to_owned();
        let e = &e;
        async move {
            let record = library::get(&e.db, &e.tenant, &id).await?;
            anyhow::Ok(serde_json::from_value::<Content>(
                record.body["content"].clone(),
            )?)
        }
    };
    // The text, then the picture: the text stays.
    e.handle(&cb(&callback_from(&menu, ":text"), 1, "text"), AT)
        .await?;
    let panel = e.handle(&input(1, "Reply text"), AT).await?;
    e.handle(&cb(&callback_from(&panel, ":media"), 1, "media"), AT)
        .await?;
    let panel = e.handle(&photo(1, "pic-1"), AT).await?;
    let content = saved(&panel).await?;
    assert_eq!(content.text, "Reply text");
    assert_eq!(content.file_id.as_deref(), Some("pic-1"));
    // The page says each is set.
    let page = panel
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|");
    assert!(
        page.contains("文本內容: ✅") && page.contains("媒體圖片: ✅"),
        "{page}"
    );
    // New text leaves the picture; a new picture leaves the text.
    e.handle(&cb(&callback_from(&panel, ":text"), 1, "text again"), AT)
        .await?;
    let panel = e.handle(&input(1, "New reply"), AT).await?;
    let content = saved(&panel).await?;
    assert_eq!(content.text, "New reply");
    assert_eq!(content.file_id.as_deref(), Some("pic-1"));
    e.handle(&cb(&callback_from(&panel, ":media"), 1, "media again"), AT)
        .await?;
    let panel = e.handle(&photo(1, "pic-2"), AT).await?;
    let content = saved(&panel).await?;
    assert_eq!(content.text, "New reply");
    assert_eq!(content.file_id.as_deref(), Some("pic-2"));
    // A picture at the text's row is refused; nothing changes.
    e.handle(&cb(&callback_from(&panel, ":text"), 1, "wrong"), AT)
        .await?;
    assert!(e.handle(&photo(1, "pic-3"), AT).await.is_err());
    let content = saved(&panel).await?;
    assert_eq!(content.file_id.as_deref(), Some("pic-2"));
    // In the group the reply is the picture with the text under it.
    e.handle(&cb(&callback_from(&panel, ":keywords"), 1, "keywords"), AT)
        .await?;
    let panel = e.handle(&input(1, "hello"), AT).await?;
    e.handle(&cb(&callback_from(&panel, ":on"), 1, "on"), AT)
        .await?;
    let update = serde_json::from_value(
        json!({"update_id":3,"message":{"message_id":3,"date":AT,"chat":{"id":-1001,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":"hello"}}),
    )?;
    let reply = e.handle(&update, AT).await?;
    assert!(
        reply.iter().any(|v| v.method == "sendPhoto"
            && v.body["photo"] == "pic-2"
            && v.body["caption"] == "New reply"),
        "{reply:?}"
    );
    // 「-」 at the media's row removes the picture alone.
    let panel = e
        .handle(
            &cb(
                &format!(
                    "ed:{}:0:view",
                    callback_from(&panel, ":text").split(':').nth(1).unwrap()
                ),
                1,
                "view",
            ),
            AT,
        )
        .await?;
    e.handle(&cb(&callback_from(&panel, ":media"), 1, "remove"), AT)
        .await?;
    let panel = e.handle(&input(1, "-"), AT).await?;
    let content = saved(&panel).await?;
    assert!(content.file_id.is_none());
    assert_eq!(content.text, "New reply");
    // A material's page has the two rows too.
    let menu = e.handle(&cb("new:mat:1", 1, "material"), AT).await?;
    let rows = callbacks(&menu);
    assert!(rows.iter().any(|c| c.ends_with(":text")));
    assert!(rows.iter().any(|c| c.ends_with(":media")));
    assert!(!rows.iter().any(|c| c.ends_with(":content")));
    // 10-03: laid out as a keyword reply's page, without the ways to match.
    let labels: Vec<Vec<&str>> = menu
        .iter()
        .rev()
        .find_map(|e| e.body["reply_markup"]["inline_keyboard"].as_array())
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|b| b["text"].as_str().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(
        labels,
        [
            vec!["✏️ 編輯名稱"],
            vec!["🔑 修改搜尋詞（0）"],
            vec!["狀態:", "開啟", "✅ 關閉"],
            vec!["📝 修改文本", "📷 修改媒體"],
            vec!["🔘 修改按鈕", "👁 預覽消息"],
            vec!["🗑 封存項目"],
            vec!["« 返回"],
        ]
    );
    // An empty one cannot be switched on; with text it can.
    assert!(
        e.handle(&cb(&callback_from(&menu, ":on"), 1, "empty on"), AT)
            .await
            .is_err()
    );
    e.handle(&cb(&callback_from(&menu, ":text"), 1, "material text"), AT)
        .await?;
    let panel = e.handle(&input(1, "Material text"), AT).await?;
    let panel = e
        .handle(&cb(&callback_from(&panel, ":on"), 1, "material on"), AT)
        .await?;
    assert!(
        panel
            .iter()
            .filter_map(|e| e.body["text"].as_str())
            .any(|t| t.contains("我的發布素材") && t.contains("狀態: ✅ 開啟")),
    );
    Ok(())
}
fn labels(effects: &[Effect]) -> Vec<Vec<String>> {
    effects
        .iter()
        .rev()
        .find_map(|e| e.body["reply_markup"]["inline_keyboard"].as_array())
        .expect("a page")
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
fn shown(effects: &[Effect]) -> String {
    effects
        .iter()
        .rev()
        .find_map(|e| {
            e.body
                .get("reply_markup")
                .and_then(|_| e.body["text"].as_str())
        })
        .expect("a page's text")
        .to_owned()
}
/// 10-04 (the 業主, with the scheduled posts' list circled: 關鍵詞的清單要像
/// 定時消息那樣管理): the keyword list is numbered rows — the reply's page,
/// on or off, delete — under a summary of each reply, and 新增 adds a row.
#[tokio::test]
async fn the_keyword_list_is_managed_as_the_scheduled_posts_list_is() -> Result<()> {
    let (e, _) = setup().await?;
    // The reader's language is 简体 (a preference is kept for a known user).
    let tester: gouer::model::User = serde_json::from_value(json!({"id":1,"first_name":"Tester"}))?;
    e.db.save_user(&e.tenant, &tester).await?;
    e.db.set_preferences(&e.tenant, 1, "zh-CN", "Asia/Shanghai")
        .await?;
    sqlx::query(
        &e.db.sql(
            "INSERT INTO chats (tenant,chat_id,kind,title,owner_id,active) VALUES (?,?,?,?,?,1)",
        ),
    )
    .bind(&e.tenant)
    .bind(-1001)
    .bind("supergroup")
    .bind("甲<群>")
    .bind(1)
    .execute(&e.db.pool)
    .await?;
    // Empty: only 新增 and the way back; no 草稿 wording.
    let list = e.handle(&cb("lib:kw:-1001:0", 1, "list"), AT).await?;
    assert_eq!(labels(&list), [vec!["⊕ 新增"], vec!["« 返回"]]);
    let text = shown(&list);
    assert_eq!(
        text,
        "💬 <b>关键词回复</b>\n\n设置 <b>甲&lt;群&gt;</b> 有人发的消息符合关键词时自动回复的消息\n\n尚未创建回复"
    );
    // 新增 adds a row and stays on the list: named, off, nothing set.
    let list = e.handle(&cb("new:kw:-1001", 1, "first"), AT).await?;
    assert_eq!(
        labels(&list),
        [
            vec!["💬 回复1", "❌ 关闭", "🗑 删除"],
            vec!["⊕ 新增"],
            vec!["« 返回"],
        ]
    );
    let text = shown(&list);
    assert!(
        text.contains(
            "回复 1 名称:关键词回复\n ├状态: ❌ 关闭\n ├关键词: -\n ├匹配方式: 完全匹配\n ├媒体图片: ❌\n ├链接按钮: ❌\n └文本内容: ❌"
        ),
        "{text}"
    );
    // The same click delivered again adds nothing.
    let again = e.handle(&cb("new:kw:-1001", 1, "first"), AT).await?;
    assert_eq!(labels(&again).len(), 3);
    // Switched on from the list while nothing is set: refused, still off.
    let toggle = callback_from(&list, ":toggle:0");
    assert!(e.handle(&cb(&toggle, 1, "on empty"), AT).await.is_err());
    // Filled in from its page (the row's first key), then on from the list.
    let panel = e
        .handle(&cb(&callback_from(&list, ":0:view"), 1, "open"), AT)
        .await?;
    e.handle(&cb(&callback_from(&panel, ":text"), 1, "text"), AT)
        .await?;
    let panel = e.handle(&input(1, "价格见置顶 <b>"), AT).await?;
    e.handle(&cb(&callback_from(&panel, ":keywords"), 1, "words"), AT)
        .await?;
    let panel = e.handle(&input(1, "价格\n多少钱"), AT).await?;
    e.handle(&cb(&callback_from(&panel, ":title"), 1, "name"), AT)
        .await?;
    let panel = e.handle(&input(1, "报价 & <问>"), AT).await?;
    // « 返回 on its page is the list.
    let back = callbacks(&panel)
        .into_iter()
        .find(|c| c == "lib:kw:-1001:0")
        .expect("the way back to the list");
    let list = e.handle(&cb(&back, 1, "back"), AT).await?;
    let text = shown(&list);
    assert!(
        text.contains(
            "回复 1 名称:报价 &amp; &lt;问&gt;\n ├状态: ❌ 关闭\n ├关键词: 价格、多少钱\n ├匹配方式: 完全匹配\n ├媒体图片: ❌\n ├链接按钮: ❌\n └文本内容: ✅"
        ),
        "{text}"
    );
    let list = e
        .handle(&cb(&callback_from(&list, ":toggle:0"), 1, "on"), AT)
        .await?;
    assert_eq!(labels(&list)[0], ["💬 回复1", "✅ 开启", "🗑 删除"]);
    assert!(shown(&list).contains("├状态: ✅ 开启"));
    assert_eq!(library::keywords(&e.db, &e.scope(-1001)).await?.len(), 1);
    // A second one lands after the first: the numbers stay as they are.
    let list = e.handle(&cb("new:kw:-1001", 1, "second"), AT + 5).await?;
    assert_eq!(
        labels(&list),
        [
            vec!["💬 回复1", "✅ 开启", "🗑 删除"],
            vec!["💬 回复2", "❌ 关闭", "🗑 删除"],
            vec!["⊕ 新增"],
            vec!["« 返回"],
        ]
    );
    assert!(shown(&list).contains("回复 2 名称:关键词回复"));
    // Off again from the list; the list stays.
    let first_toggle = callbacks(&list)
        .into_iter()
        .find(|c| c.ends_with(":toggle:0"))
        .unwrap();
    let list = e.handle(&cb(&first_toggle, 1, "off"), AT + 6).await?;
    assert_eq!(labels(&list)[0], ["💬 回复1", "❌ 关闭", "🗑 删除"]);
    assert!(library::keywords(&e.db, &e.scope(-1001)).await?.is_empty());
    // 删除 asks first; confirmed, the row goes and the other is 回复1.
    let delete = callbacks(&list)
        .into_iter()
        .find(|c| c.ends_with(":archive"))
        .unwrap();
    let confirm = e.handle(&cb(&delete, 1, "delete"), AT + 7).await?;
    assert_eq!(labels(&confirm), [vec!["确认", "返回"]]);
    let list = e
        .handle(
            &cb(&callback_from(&confirm, ":yes_archive"), 1, "confirmed"),
            AT + 8,
        )
        .await?;
    assert_eq!(
        labels(&list),
        [
            vec!["💬 回复1", "❌ 关闭", "🗑 删除"],
            vec!["⊕ 新增"],
            vec!["« 返回"],
        ]
    );
    let text = shown(&list);
    assert!(
        text.contains("回复 1 名称:关键词回复") && !text.contains("报价"),
        "{text}"
    );
    // More than ten: the eleventh is on the second page, where 新增 lands.
    let mut last = vec![];
    for n in 0..10 {
        last = e
            .handle(&cb("new:kw:-1001", 1, &format!("more-{n}")), AT + 10 + n)
            .await?;
    }
    let rows = labels(&last);
    assert_eq!(rows[0], ["💬 回复11", "❌ 关闭", "🗑 删除"]);
    assert_eq!(rows[1], ["⊕ 新增"]);
    assert_eq!(rows[2], ["◀"]);
    assert!(callbacks(&last).iter().any(|c| c.ends_with(":toggle:1")));
    let first_page = e
        .handle(&cb("lib:kw:-1001:0", 1, "page 0"), AT + 30)
        .await?;
    let rows = labels(&first_page);
    assert_eq!(rows.len(), 13);
    assert_eq!(rows[9], ["💬 回复10", "❌ 关闭", "🗑 删除"]);
    assert_eq!(rows[11], ["▶"]);
    // The publishing materials' list and the lotteries' are as they were.
    let materials = e.handle(&cb("lib:mat:1:0", 1, "materials"), AT).await?;
    assert_eq!(labels(&materials)[0], ["⊕ 新建草稿"]);
    let lotteries = e.handle(&cb("lib:lot:-1001:0", 1, "lotteries"), AT).await?;
    assert_eq!(labels(&lotteries)[0], ["⊕ 新建草稿"]);
    Ok(())
}
#[tokio::test]
async fn concurrent_edit_rejects_stale_and_forged_sessions() -> Result<()> {
    let (e, _) = setup().await?;
    let r = library::create(&e.db, &e.scope(-1001), "kw", 1, "same", AT).await?;
    let same = library::create(&e.db, &e.scope(-1001), "kw", 1, "same", AT).await?;
    assert_eq!(r.id, same.id);
    let field = format!("ed:{}:{}:title", r.id, r.revision);
    e.handle(&cb(&field, 1, "a"), AT).await?;
    e.handle(&cb(&field, 2, "b"), AT).await?;
    e.handle(&input(1, "First change"), AT).await?;
    assert!(e.handle(&input(2, "Stale overwrite"), AT).await.is_err());
    assert_eq!(
        library::get(&e.db, &e.tenant, &r.id).await?.title(),
        "First change"
    );
    assert!(
        e.handle(&cb(&format!("ed:{}:0:view", r.id), 42, "forged"), AT)
            .await
            .is_err()
    );
    assert!(library::get(&e.db, "other_tenant", &r.id).await.is_err());
    Ok(())
}
#[tokio::test]
async fn materials_search_is_personal_and_keeps_photo_entities_and_buttons() -> Result<()> {
    let (e, _) = setup().await?;
    for (owner, title) in [(1, "Owner one"), (2, "Owner two")] {
        let r = library::create(&e.db, &e.scope(owner), "mat", owner, "material", AT).await?;
        let mut body = r.body.clone();
        body["title"] = json!(title);
        body["keywords"] = json!(["catalog"]);
        body["content"] = serde_json::to_value(Content {
            text: "A photo".into(),
            media_kind: Some("photo".into()),
            file_id: Some(format!("file_{owner}")),
            entities: vec![json!({"type":"bold","offset":0,"length":7})],
            buttons: vec![vec![
                json!({"text":"Info","url":"https://example.org","style":"primary"}),
            ]],
            ..Default::default()
        })?;
        library::save(&e.db, &r, body, "active", 1, AT).await?;
    }
    let result=e.handle(&serde_json::from_value(json!({"update_id":10,"inline_query":{"id":"q","from":{"id":1,"first_name":"One"},"query":"catalog","offset":""}}))?,AT).await?;
    let result = &result[0].body;
    assert_eq!(result["is_personal"], true);
    assert_eq!(result["cache_time"], 0);
    let items = result["results"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["photo_file_id"], "file_1");
    assert_eq!(items[0]["caption_entities"][0]["type"], "bold");
    assert_eq!(
        items[0]["reply_markup"]["inline_keyboard"][0][0]["style"],
        "primary"
    );
    let stolen = library::list(&e.db, &e.scope(2), "mat", 1, 0).await?;
    assert!(stolen.is_empty());
    let r = library::list(&e.db, &e.scope(2), "mat", 2, 0)
        .await?
        .remove(0);
    assert!(
        e.handle(&cb(&format!("ed:{}:0:view", r.id), 1, "stolen"), AT)
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn announcement_restart_coalesces_missed_slots_and_edit_invalidates_old_send() -> Result<()> {
    let (e, api) = setup().await?;
    let r = library::create(&e.db, &e.scope(-1001), "ann", 1, "announce", AT).await?;
    let mut body = r.body.clone();
    body["content"] = json!({"text":"Scheduled"});
    body["schedule"] = json!({"kind":"interval","origin":AT+60,"seconds":60});
    let r = library::save(&e.db, &r, body, "active", 1, AT).await?;
    let (e1, e2) = tokio::join!(schedule_once(&e, AT + 3600), schedule_once(&e, AT + 3600));
    e1?;
    e2?;
    let job = e.db.claim_job(&e.tenant, AT + 3600).await?.unwrap();
    assert!(e.db.claim_job(&e.tenant, AT + 3600).await?.is_none());
    let mut body = r.body.clone();
    body["content"] = json!({"text":"Changed"});
    library::save(&e.db, &r, body, "active", 1, AT + 3600).await?;
    execute_job(&e, &job).await?;
    assert!(api.calls.lock().unwrap().is_empty());
    let state: String = sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
        .bind(&job.id)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(state, "cancelled");
    schedule_once(&e, AT + 3660).await?;
    let job = e.db.claim_job(&e.tenant, AT + 3660).await?.unwrap();
    execute_job(&e, &job).await?;
    let calls = api.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["text"], "Changed");
    Ok(())
}
#[tokio::test]
async fn one_off_missed_announcement_sends_once_after_restart() -> Result<()> {
    let (e, _) = setup().await?;
    let r = library::create(&e.db, &e.scope(-1001), "ann", 1, "once", AT).await?;
    let mut body = r.body.clone();
    body["content"] = json!({"text":"Once"});
    body["schedule"] = json!({"kind":"once","at":AT+60});
    library::save(&e.db, &r, body, "active", 1, AT).await?;
    schedule_once(&e, AT + 10000).await?;
    schedule_once(&e, AT + 10001).await?;
    let job = e.db.claim_job(&e.tenant, AT + 10001).await?.unwrap();
    execute_job(&e, &job).await?;
    schedule_once(&e, AT + 20000).await?;
    assert!(e.db.claim_job(&e.tenant, AT + 20000).await?.is_none());
    assert_eq!(library::get(&e.db, &e.tenant, &r.id).await?.next_due, 0);
    Ok(())
}
#[tokio::test]
async fn lottery_draft_publish_is_atomic_immutable_and_requires_confirmation() -> Result<()> {
    let (e, _) = setup().await?;
    // The type first (09-30), then the draft.
    let types = e.handle(&cb("new:lot:-1001", 1, "types"), AT).await?;
    let panel = e
        .handle(&cb(&callback_from(&types, ":general"), 1, "lottery"), AT)
        .await?;
    let publish = callback_from(&panel, ":publish");
    let confirmation = e.handle(&cb(&publish, 1, "confirm-screen"), AT).await?;
    let count: i64 = sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM lotteries WHERE tenant=?"))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(count, 0);
    e.handle(
        &cb(&callback_from(&confirmation, ":yes_publish"), 1, "publish"),
        AT,
    )
    .await?;
    assert!(
        e.handle(&cb(&callback_from(&panel, ":title"), 1, "stale"), AT)
            .await
            .is_err()
    );
    let count: i64 = sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM lotteries WHERE tenant=?"))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(count, 1);
    assert!(
        e.handle(
            &cb(&callback_from(&confirmation, ":yes_publish"), 1, "replay"),
            AT
        )
        .await
        .is_err()
    );
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    assert_eq!(job.kind, "telegram");
    assert!(e.db.claim_job(&e.tenant, AT).await?.is_none());
    Ok(())
}
#[test]
fn schedule_editor_handles_local_time_and_rejects_ambiguous_dates() -> Result<()> {
    let s = parse_schedule("每週 1,3,5 09:30 Asia/Taipei", "UTC", AT)?;
    assert!(matches!(
        s,
        Schedule::Weekly {
            hour: 9,
            minute: 30,
            ..
        }
    ));
    assert!(parse_schedule("每 0 分鐘", "UTC", AT).is_err());
    assert!(parse_schedule("每週 8 09:30", "UTC", AT).is_err());
    assert!(parse_date("2027-03-14 02:30 America/New_York", "UTC", AT).is_err());
    assert!(parse_date("2027-11-07 01:30 America/New_York", "UTC", AT).is_err());
    assert!(parse_schedule("once 2028-01-01 10:00 Asia/Taipei", "UTC", AT).is_ok());
    Ok(())
}

#[test]
fn personalized_rich_text_keeps_entity_boundaries_and_does_not_expand_names() -> Result<()> {
    use gouer::model::User;
    let content = Content {
        text: "Hi {USER} 🎉 End".into(),
        entities: vec![
            json!({"type":"bold","offset":3,"length":6}),
            json!({"type":"custom_emoji","offset":10,"length":2,"custom_emoji_id":"123"}),
            json!({"type":"italic","offset":13,"length":3}),
        ],
        ..Default::default()
    };
    let effect = content.render(
        1,
        Some(&User {
            id: 42,
            first_name: "{ID}🦀".into(),
            ..Default::default()
        }),
        "",
    )?;
    assert_eq!(effect.body["text"], "Hi {ID}🦀 🎉 End");
    // The replacement happens to have the same UTF-16 width as the placeholder.
    assert_eq!(effect.body["entities"][0]["length"], 6);
    assert_eq!(effect.body["entities"][1]["offset"], 10);
    let effect = content.render(
        1,
        Some(&User {
            id: 42,
            first_name: "魚".into(),
            ..Default::default()
        }),
        "",
    )?;
    assert_eq!(effect.body["text"], "Hi 魚 🎉 End");
    assert_eq!(effect.body["entities"][0]["length"], 1);
    assert_eq!(effect.body["entities"][1]["offset"], 5);
    assert_eq!(effect.body["entities"][2]["offset"], 8);
    Ok(())
}
#[tokio::test]
async fn cancelling_input_and_archiving_keep_content_but_disable_use() -> Result<()> {
    let (e, _) = setup().await?;
    let r = library::create(&e.db, &e.scope(-1001), "kw", 1, "archive", AT).await?;
    let mut body = r.body.clone();
    body["keywords"] = json!(["hi"]);
    body["content"] = json!({"text":"Hello"});
    let r = library::save(&e.db, &r, body, "active", 1, AT).await?;
    e.handle(
        &cb(&format!("ed:{}:{}:title", r.id, r.revision), 1, "begin"),
        AT,
    )
    .await?;
    e.handle(&input(1, "/cancel"), AT).await?;
    assert!(e.handle(&input(1, "Ignored input"), AT).await?.is_empty());
    let before = library::get(&e.db, &e.tenant, &r.id).await?;
    assert_eq!(before.title(), r.title());
    let r = library::save(&e.db, &r, r.body.clone(), "archived", 1, AT).await?;
    assert_eq!(r.body["content"]["text"], "Hello");
    assert!(library::keywords(&e.db, &e.scope(-1001)).await?.is_empty());
    assert!(
        library::list(&e.db, &e.scope(-1001), "kw", 1, 0)
            .await?
            .is_empty()
    );
    Ok(())
}

#[test]
fn button_editor_preserves_original_colors_emoji_and_hyphenated_urls() -> Result<()> {
    use gouer::{content::message::parse_buttons_message, model::Message};
    let message: Message = serde_json::from_value(
        json!({"message_id":1,"date":AT,"chat":{"id":1,"type":"private"},"text":"藍色-💙-官方-網站-https://example.org/some-page?a=with-dash && 更多 - tg://resolve?domain=channel","entities":[{"type":"custom_emoji","offset":3,"length":2,"custom_emoji_id":"1234567890"}]}),
    )?;
    let rows = parse_buttons_message(&message)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[0][0]["style"], "primary");
    assert_eq!(rows[0][0]["icon_custom_emoji_id"], "1234567890");
    assert_eq!(rows[0][0]["text"], "官方-網站");
    assert_eq!(
        rows[0][0]["url"],
        "https://example.org/some-page?a=with-dash"
    );
    Ok(())
}
#[tokio::test]
async fn simultaneous_settings_edits_preserve_unrelated_fields_and_content_buttons() -> Result<()> {
    use gouer::bot::settings;
    let (e, _) = setup().await?;
    let scope = e.scope(-1001);
    let a = input(1, "2");
    let b = input(2, "20");
    let (ra, rb) = tokio::join!(
        settings::set_field(
            &e.db,
            &scope,
            "points",
            "message_points",
            a.message().unwrap()
        ),
        settings::set_field(
            &e.db,
            &scope,
            "points",
            "checkin_points",
            b.message().unwrap()
        )
    );
    ra?;
    rb?;
    let value = settings::current(&e.db, &scope, "points").await?;
    assert_eq!(value["message_points"], 2);
    assert_eq!(value["checkin_points"], 20);
    settings::set_field(
        &e.db,
        &scope,
        "welcome",
        "buttons",
        input(1, "Info - https://example.org").message().unwrap(),
    )
    .await?;
    // The text is set on its own since 10-03 and leaves the buttons alone.
    settings::set_field(
        &e.db,
        &scope,
        "welcome",
        "text",
        input(1, "Welcome!").message().unwrap(),
    )
    .await?;
    let value = settings::current(&e.db, &scope, "welcome").await?;
    assert_eq!(value["content"]["text"], "Welcome!");
    assert_eq!(value["content"]["buttons"][0][0]["text"], "Info");
    assert!(
        settings::set_field(
            &e.db,
            &e.scope(-1002),
            "welcome",
            "enabled",
            input(1, "true").message().unwrap()
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn dice_and_report_lotteries_require_the_actual_group_event() -> Result<()> {
    use gouer::engagement::lottery::{self, Kind, Lottery};
    let (e, _) = setup().await?;
    let scope = e.scope(-1001);
    let dice = Lottery {
        kind: Kind::Dice,
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &dice, AT).await?;
    let report = Lottery {
        kind: Kind::Report,
        report_chat: -1002,
        report_keyword: "arrived".into(),
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &report, AT).await?;
    let hint = e
        .handle(&cb(&format!("lottery:{}", dice.id), 42, "button"), AT)
        .await?;
    assert!(hint[0].body["text"].as_str().unwrap().contains('🎲'));
    for (id, chat, emoji, text, forward) in [
        (1, -1001, "🏀", "", false),
        (2, -1001, "🎲", "", true),
        (3, -1002, "🎲", "", false),
        (4, -1001, "🎲", "", false),
        (5, -1001, "", "arrived", false),
        (6, -1002, "", "arrived", false),
    ] {
        let mut message = json!({"message_id":id,"date":AT,"chat":{"id":chat,"type":"supergroup"},"from":{"id":42,"first_name":"Player"},"text":text});
        if !emoji.is_empty() {
            message["dice"] = json!({"emoji":emoji,"value":6});
        }
        if forward {
            message["forward_origin"] = json!({"type":"user"});
        }
        e.handle(
            &serde_json::from_value(json!({"update_id":100+id,"message":message}))?,
            AT,
        )
        .await?;
        let count: i64 = sqlx::query_scalar(
            &e.db
                .sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id IN (?,?)"),
        )
        .bind(&dice.id)
        .bind(&report.id)
        .fetch_one(&e.db.pool)
        .await?;
        assert_eq!(
            count,
            if id < 4 {
                0
            } else if id < 6 {
                1
            } else {
                2
            }
        );
    }
    Ok(())
}
#[tokio::test]
async fn concurrent_content_edits_have_one_winner_and_expired_input_does_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    let r = library::create(&e.db, &e.scope(-1001), "kw", 1, "race", AT).await?;
    let mut a = r.body.clone();
    a["title"] = json!("A");
    let mut b = r.body.clone();
    b["title"] = json!("B");
    let (a, b) = tokio::join!(
        library::save(&e.db, &r, a, "draft", 1, AT),
        library::save(&e.db, &r, b, "draft", 2, AT)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let r = library::get(&e.db, &e.tenant, &r.id).await?;
    e.handle(
        &cb(&format!("ed:{}:{}:title", r.id, r.revision), 1, "input"),
        AT,
    )
    .await?;
    assert!(
        e.handle(&input(1, "Expired edit"), AT + 601)
            .await?
            .is_empty()
    );
    assert_eq!(
        library::get(&e.db, &e.tenant, &r.id).await?.title(),
        r.title()
    );
    Ok(())
}
