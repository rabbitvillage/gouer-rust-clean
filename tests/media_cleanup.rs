//! 媒體刪除 (the 自動刪除 page): kinds are picked by tapping, videos and GIFs
//! are covered from the start, and kinds typed as file formats still count
//! (09-26: the owner asked whether videos are removed; a typed 「MP4」 used to
//! match nothing). System messages have one switch per kind (09-27, as on the
//! reference bot), and a group's old single switch still counts until a kind
//! is set on its own.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群",
                "permissions":{"can_send_messages":true}}),
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":body["chat_id"]}}),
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
    // The owner reads Simplified Chinese.
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// A member's post carrying one kind of media.
fn media(id: i64, kind: &str) -> Update {
    let file = json!({"file_id":format!("f{id}"),"file_unique_id":format!("u{id}")});
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":MEMBER,"is_bot":false,"first_name":"M"}});
    match kind {
        "photo" => message["photo"] = json!([file]),
        // A GIF also carries the document it was sent as.
        "animation" => {
            message["animation"] = file.clone();
            message["document"] = file;
        }
        _ => message[kind] = file,
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
/// The owner typing in their private chat (an open input takes it).
fn typed(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"is_bot":false,"first_name":"O"},
        "text":text}}))
    .unwrap()
}
/// The page a click lands on (in place or new).
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .rev()
        .find(|x| {
            x.body.get("reply_markup").is_some()
                && matches!(x.method.as_str(), "sendMessage" | "editMessageText")
        })
        .expect("a page")
}
/// When the post with this message id is to be deleted, if it is queued
/// (09-29: the timed media deletion is the cleanup's one deletion per
/// message).
async fn due(e: &Engine, message: i64) -> Result<Option<i64>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(&e.db.sql(
        "SELECT body,due_at FROM jobs WHERE tenant=? AND kind='telegram' AND state='pending'",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows.into_iter().find_map(|(body, due)| {
        let effect: Value = serde_json::from_str(&body).ok()?;
        (effect["method"] == "deleteMessages" && effect["body"]["message_ids"] == json!([message]))
            .then_some(due)
    }))
}
/// Whether the post with this message id is queued for deletion.
async fn queued(e: &Engine, message: i64) -> Result<bool> {
    Ok(due(e, message).await?.is_some())
}
/// A system message of one kind, as Telegram sends it to the group.
fn service(id: i64, key: &str) -> Update {
    let member = json!({"id":MEMBER,"is_bot":false,"first_name":"M"});
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},"from":member});
    message[key] = match key {
        "new_chat_members" => json!([member]),
        "left_chat_member" => member,
        "boost_added" => json!({"boost_count":1}),
        "pinned_message" => json!({"message_id":5,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"text":"置頂"}),
        "new_chat_photo" => json!([{"file_id":"p","file_unique_id":"p","width":1,"height":1}]),
        "delete_chat_photo" => json!(true),
        "new_chat_title" => json!("新群名"),
        _ => unreachable!("{key}"),
    };
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
const SERVICE: [&str; 7] = [
    "new_chat_members",
    "left_chat_member",
    "boost_added",
    "pinned_message",
    "new_chat_photo",
    "delete_chat_photo",
    "new_chat_title",
];
/// Whether handling the update deletes the message with this id.
async fn deletes(e: &Engine, update: &Update, message: i64) -> Result<bool> {
    Ok(e.handle(update, AT)
        .await?
        .iter()
        .any(|x| x.method == "deleteMessage" && x.body["message_id"] == message))
}
async fn kinds(e: &Engine) -> Result<Value> {
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    Ok(stored["media_kinds"].clone())
}

#[tokio::test]
async fn videos_and_gifs_are_covered_from_the_start_and_kinds_are_tapped() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("删除种类: 视频 MP4、GIF"), "{text}");
    assert!(text.contains("不用区分格式"), "{text}");
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(buttons.contains("✅ 视频 MP4") && buttons.contains("✅ GIF"));
    assert!(buttons.contains("❌ 图片") && buttons.contains("❌ 贴纸"));
    // Nothing to type any more.
    assert!(!buttons.contains(":media_kinds"), "{buttons}");
    // Switched on (5 minutes): videos and GIFs go, photos stay.
    e.handle(&click(2, &format!("p:{CHAT}:delete:media_after:300")), AT)
        .await?;
    e.handle(&media(101, "video"), AT).await?;
    e.handle(&media(102, "animation"), AT).await?;
    e.handle(&media(103, "photo"), AT).await?;
    assert!(queued(&e, 101).await? && queued(&e, 102).await?);
    assert!(!queued(&e, 103).await?);
    assert_eq!(due(&e, 101).await?, Some(AT + 300));
    // A tap adds photos.
    e.handle(
        &click(3, &format!("s:{CHAT}:delete:media_toggle:photo")),
        AT,
    )
    .await?;
    assert_eq!(kinds(&e).await?, json!(["video", "animation", "photo"]));
    e.handle(&media(104, "photo"), AT).await?;
    assert!(queued(&e, 104).await?);
    // Another takes GIFs out again.
    e.handle(
        &click(4, &format!("s:{CHAT}:delete:media_toggle:animation")),
        AT,
    )
    .await?;
    assert_eq!(kinds(&e).await?, json!(["video", "photo"]));
    e.handle(&media(105, "animation"), AT).await?;
    assert!(!queued(&e, 105).await?);
    let page = e.handle(&click(5, &format!("m:{CHAT}:delete")), AT).await?;
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(
        buttons.contains("❌ GIF") && buttons.contains("✅ 图片"),
        "{buttons}"
    );
    Ok(())
}

#[tokio::test]
async fn kinds_saved_as_formats_count_and_an_empty_list_still_means_all() -> Result<()> {
    let (e, _) = setup().await?;
    // Typed before as file formats: they used to match nothing.
    e.db.put_settings(
        &e.scope(CHAT),
        "delete",
        &json!({"media_after":60,"media_kinds":["MP4","gif"]}),
    )
    .await?;
    e.handle(&media(201, "video"), AT).await?;
    e.handle(&media(202, "animation"), AT).await?;
    e.handle(&media(203, "sticker"), AT).await?;
    assert!(queued(&e, 201).await? && queued(&e, 202).await?);
    assert!(!queued(&e, 203).await?);
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(buttons.contains("✅ 视频 MP4") && buttons.contains("✅ GIF"));
    // Saved empty (before 09-26): every kind, shown as such.
    e.db.put_settings(
        &e.scope(CHAT),
        "delete",
        &json!({"media_after":60,"media_kinds":[]}),
    )
    .await?;
    e.handle(&media(204, "sticker"), AT).await?;
    e.handle(&media(205, "voice"), AT).await?;
    assert!(queued(&e, 204).await? && queued(&e, 205).await?);
    let page = e.handle(&click(2, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("删除种类: 全部"), "{text}");
    // Leaving one out keeps all the others.
    e.handle(
        &click(3, &format!("s:{CHAT}:delete:media_toggle:sticker")),
        AT,
    )
    .await?;
    assert_eq!(
        kinds(&e).await?,
        json!([
            "video",
            "animation",
            "photo",
            "document",
            "voice",
            "video_note",
            "audio"
        ])
    );
    Ok(())
}

#[tokio::test]
async fn the_last_kind_cannot_be_left_out() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "delete",
        &json!({"media_after":60,"media_kinds":["video"]}),
    )
    .await?;
    // Refused with a reason (shown as the tap's alert), nothing changes.
    let error = e
        .handle(
            &click(1, &format!("s:{CHAT}:delete:media_toggle:video")),
            AT,
        )
        .await
        .expect_err("the last kind cannot go");
    assert_eq!(kinds(&e).await?, json!(["video"]));
    let said = gouer::bot::editor::error_text(&error, "zh-CN").unwrap_or_default();
    assert!(said.contains("至少要保留一种媒体"), "{said}");
    Ok(())
}

#[tokio::test]
async fn the_media_time_is_typed_to_the_second() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let buttons = screen(&page).body["reply_markup"].to_string();
    // No preset minutes any more (09-26); the time is typed.
    for preset in [60, 300, 600] {
        assert!(!buttons.contains(&format!("p:{CHAT}:delete:media_after:{preset}")));
    }
    assert!(buttons.contains(&format!("f:{CHAT}:delete:media_after")));
    let prompt = e
        .handle(&click(2, &format!("f:{CHAT}:delete:media_after")), AT)
        .await?;
    let asked = screen(&prompt).body["text"].as_str().unwrap().to_owned();
    assert!(
        asked.contains("1分30秒") && asked.contains("精确到秒"),
        "{asked}"
    );
    let page = e.handle(&typed(3, "1分30秒"), AT).await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    assert_eq!(stored["media_after"], 90);
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("媒体删除: 发出后 1 分 30 秒"), "{text}");
    // A video now goes 90 seconds after it was posted.
    e.handle(&media(301, "video"), AT).await?;
    assert_eq!(due(&e, 301).await?, Some(AT + 90));
    // Other ways to write it, and what is not a time.
    for (text, seconds) in [
        ("45", 45),
        ("45秒", 45),
        ("2m", 120),
        ("2分鐘", 120),
        ("1m30s", 90),
        ("1h5m", 3900),
        ("1小時", 3600),
        ("1分30", 90),
    ] {
        assert_eq!(
            gouer::bot::settings::parse_duration(text),
            Some(seconds),
            "{text}"
        );
    }
    for text in ["abc", "5x", "分", "", "1.5m"] {
        assert_eq!(gouer::bot::settings::parse_duration(text), None, "{text}");
    }
    // Past the longest delay: refused, the time stays.
    e.handle(&click(4, &format!("f:{CHAT}:delete:media_after")), AT)
        .await?;
    let _ = e.handle(&typed(5, "999999"), AT).await;
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    assert_eq!(stored["media_after"], 90);
    // 「不刪除」 turns it off.
    let page = e.handle(&click(6, &format!("m:{CHAT}:delete")), AT).await?;
    assert!(
        screen(&page).body["reply_markup"]
            .to_string()
            .contains(&format!("p:{CHAT}:delete:media_after:0"))
    );
    e.handle(&click(7, &format!("p:{CHAT}:delete:media_after:0")), AT)
        .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    assert_eq!(stored["media_after"], 0);
    Ok(())
}

#[tokio::test]
async fn each_kind_of_system_message_has_its_own_switch() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    for line in [
        "入群消息: ❌",
        "退群消息: ❌",
        "助推消息: ❌",
        "置顶消息: ❌",
        "修改头像: ❌",
        "修改名称: ❌",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let buttons = screen(&page).body["reply_markup"].to_string();
    for field in ["join", "leave", "boost", "pin", "photo", "title"] {
        for value in ["true", "false"] {
            let callback = format!("s:{CHAT}:delete:{field}:{value}");
            assert!(buttons.contains(&callback), "{callback}");
        }
    }
    // The one switch for all of them is gone from the page.
    assert!(!buttons.contains(":delete:service"), "{buttons}");
    // Off from the start: every kind stays.
    for (n, key) in SERVICE.iter().enumerate() {
        let id = 10 + n as i64;
        assert!(!deletes(&e, &service(id, key), id).await?, "{key}");
    }
    // Pins and boosts on: only those go.
    e.handle(&click(2, &format!("s:{CHAT}:delete:pin:true")), AT)
        .await?;
    e.handle(&click(3, &format!("s:{CHAT}:delete:boost:true")), AT)
        .await?;
    for (n, key) in SERVICE.iter().enumerate() {
        let id = 20 + n as i64;
        let gone = deletes(&e, &service(id, key), id).await?;
        assert_eq!(
            gone,
            matches!(*key, "pinned_message" | "boost_added"),
            "{key}"
        );
    }
    // The photo switch covers a new photo and a removed one.
    e.handle(&click(4, &format!("s:{CHAT}:delete:photo:true")), AT)
        .await?;
    assert!(deletes(&e, &service(30, "new_chat_photo"), 30).await?);
    assert!(deletes(&e, &service(31, "delete_chat_photo"), 31).await?);
    let page = e.handle(&click(5, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    for line in [
        "置顶消息: ✅",
        "助推消息: ✅",
        "修改头像: ✅",
        "入群消息: ❌",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    Ok(())
}

#[tokio::test]
async fn the_old_single_switch_counts_until_a_kind_is_set() -> Result<()> {
    let (e, _) = setup().await?;
    // Saved before 09-27: one switch for every system message.
    e.db.put_settings(&e.scope(CHAT), "delete", &json!({"service":true}))
        .await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("入群消息: ✅") && text.contains("修改名称: ✅"),
        "{text}"
    );
    assert!(deletes(&e, &service(10, "new_chat_members"), 10).await?);
    assert!(deletes(&e, &service(11, "left_chat_member"), 11).await?);
    // Leaves turned off on their own; the rest still follow the old switch.
    e.handle(&click(2, &format!("s:{CHAT}:delete:leave:false")), AT)
        .await?;
    assert!(!deletes(&e, &service(12, "left_chat_member"), 12).await?);
    assert!(deletes(&e, &service(13, "new_chat_title"), 13).await?);
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    assert_eq!(
        (stored["leave"].clone(), stored["service"].clone()),
        (json!(false), json!(true))
    );
    let page = e.handle(&click(3, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("退群消息: ❌") && text.contains("入群消息: ✅"),
        "{text}"
    );
    Ok(())
}
