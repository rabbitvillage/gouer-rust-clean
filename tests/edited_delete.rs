//! 刪除已編輯訊息 (1.1 補六十一, 10-28; the user: 「小明編輯了自己的訊息，由
//! 110變成111。這時候，機器人就要把 111 這則訊息給刪除，但不需要提供任何的
//! 通知。這個功能要設計成開關」): a switch on 自動刪除, off unless turned on.
//! A member's message goes at once once they change what it says or shows;
//! administrators and the 白名單 (by its cleanup switch) are passed by (the
//! user's choice). Telegram's edits that change nothing (a member tag, a
//! reaction: 202 of 331 on the owner's host, 10-24 to 10-28) take nothing.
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
    moderation::{edited::WINDOW, rules::CleanupSettings},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
const MEMBER: i64 = 42;
/// A member on the group's 白名單.
const LISTED: i64 = 44;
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
                Some(ADMIN) | Some(BOT) => {
                    json!({"status":"administrator","user":{"id":body["user_id"]},
                    "can_delete_messages":true,"can_restrict_members":true})
                }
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
async fn switch_on(e: &Engine) -> Result<()> {
    e.db.put_settings(&e.scope(CHAT), "delete", &json!({"edited":true}))
        .await
}
fn message(id: i64, from: i64, date: i64, extra: Value) -> Value {
    let mut message = json!({"message_id":id,"date":date,
        "chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":from,"is_bot":false,"first_name":"M"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    message
}
/// A message as sent, at `AT`.
fn sent(id: i64, from: i64, extra: Value) -> Update {
    sent_at(id, from, AT, extra)
}
fn sent_at(id: i64, from: i64, date: i64, extra: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":message(id, from, date, extra)}))
        .unwrap()
}
/// Its new version, as Telegram hands an edit over: the first date kept,
/// `edit_date` when it changed (refreshed by the platform's own edits too).
fn edited(update: i64, id: i64, from: i64, date: i64, at: i64, extra: Value) -> Update {
    let mut message = message(id, from, date, extra);
    message["edit_date"] = json!(at);
    serde_json::from_value(json!({"update_id":update,"edited_message":message})).unwrap()
}
/// When the message with this id is to be deleted, if it is queued.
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
async fn queued(e: &Engine, message: i64) -> Result<bool> {
    Ok(due(e, message).await?.is_some())
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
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

#[tokio::test]
async fn a_members_changed_message_goes_at_once_without_a_word() -> Result<()> {
    let (e, api) = setup().await?;
    switch_on(&e).await?;
    e.handle(&sent(1, MEMBER, json!({"text":"110"})), AT)
        .await?;
    assert!(!queued(&e, 1).await?);
    // 110 becomes 111 half a minute later: it goes as the edit arrives.
    let effects = e
        .handle(
            &edited(2, 1, MEMBER, AT, AT + 30, json!({"text":"111"})),
            AT + 30,
        )
        .await?;
    assert_eq!(due(&e, 1).await?, Some(AT + 30));
    // Nothing is said, in the group or anywhere.
    assert!(
        effects
            .iter()
            .all(|x| !matches!(x.method.as_str(), "sendMessage" | "sendPhoto")),
        "{effects:?}"
    );
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method != "sendMessage")
    );
    Ok(())
}

#[tokio::test]
async fn edits_that_change_nothing_a_member_wrote_take_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    switch_on(&e).await?;
    e.handle(&sent(1, MEMBER, json!({"text":"110"})), AT)
        .await?;
    // A member tag given (the owner's host, 10-27: 25 of one member's
    // messages handed over again at once) and a reaction: same words, a
    // fresh edit date.
    e.handle(
        &edited(
            2,
            1,
            MEMBER,
            AT,
            AT + 100,
            json!({"text":"110","sender_tag":"龟龟"}),
        ),
        AT + 100,
    )
    .await?;
    e.handle(
        &edited(3, 1, MEMBER, AT, AT + 200, json!({"text":"110"})),
        AT + 200,
    )
    .await?;
    assert!(!queued(&e, 1).await?);
    // A picture handed over with another file_id, the same file.
    e.handle(
        &sent(
            4,
            MEMBER,
            json!({"photo":[{"file_id":"small","file_unique_id":"s1"},{"file_id":"a","file_unique_id":"p1"}],"caption":"看"}),
        ),
        AT,
    )
    .await?;
    e.handle(
        &edited(
            5,
            4,
            MEMBER,
            AT,
            AT + 60,
            json!({"photo":[{"file_id":"small2","file_unique_id":"s1"},{"file_id":"b","file_unique_id":"p1"}],"caption":"看"}),
        ),
        AT + 60,
    )
    .await?;
    assert!(!queued(&e, 4).await?);
    // A live location moving, and a mention of someone since renamed.
    e.handle(
        &sent(
            6,
            MEMBER,
            json!({"location":{"latitude":25.0,"longitude":121.5,"live_period":900}}),
        ),
        AT,
    )
    .await?;
    e.handle(
        &edited(
            7,
            6,
            MEMBER,
            AT,
            AT + 30,
            json!({"location":{"latitude":25.01,"longitude":121.52,"live_period":900}}),
        ),
        AT + 30,
    )
    .await?;
    let mention = |name: &str| json!({"text":"問小明","entities":[{"type":"text_mention","offset":1,"length":2,"user":{"id":50,"is_bot":false,"first_name":name}}]});
    e.handle(&sent(8, MEMBER, mention("小明")), AT).await?;
    e.handle(&edited(9, 8, MEMBER, AT, AT + 30, mention("明明")), AT + 30)
        .await?;
    assert!(!queued(&e, 6).await? && !queued(&e, 8).await?);
    // Then the member does change it.
    e.handle(
        &edited(10, 1, MEMBER, AT, AT + 300, json!({"text":"111"})),
        AT + 300,
    )
    .await?;
    assert_eq!(due(&e, 1).await?, Some(AT + 300));
    Ok(())
}

#[tokio::test]
async fn words_captions_media_and_hidden_links_all_count() -> Result<()> {
    let (e, _) = setup().await?;
    switch_on(&e).await?;
    let photo = |unique: &str, caption: &str| json!({"photo":[{"file_id":format!("f{unique}"),"file_unique_id":unique}],"caption":caption});
    let link = |url: &str| json!({"text":"點這裡","entities":[{"type":"text_link","offset":0,"length":3,"url":url}]});
    e.handle(&sent(1, MEMBER, photo("p1", "原價")), AT).await?;
    e.handle(&sent(2, MEMBER, photo("p2", "原圖")), AT).await?;
    e.handle(&sent(3, MEMBER, link("https://a.test")), AT)
        .await?;
    // The caption changed; the picture replaced; only the link behind the
    // words (先發正常話、再編輯成廣告).
    e.handle(
        &edited(11, 1, MEMBER, AT, AT + 9, photo("p1", "特價")),
        AT + 9,
    )
    .await?;
    e.handle(
        &edited(12, 2, MEMBER, AT, AT + 9, photo("p9", "原圖")),
        AT + 9,
    )
    .await?;
    e.handle(
        &edited(13, 3, MEMBER, AT, AT + 9, link("https://ad.test")),
        AT + 9,
    )
    .await?;
    for id in 1..=3 {
        assert_eq!(due(&e, id).await?, Some(AT + 9), "message {id}");
    }
    Ok(())
}

#[tokio::test]
async fn administrators_and_the_whitelist_are_passed_by() -> Result<()> {
    let (e, _) = setup().await?;
    switch_on(&e).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![LISTED],
            ..Default::default()
        },
    )
    .await?;
    for (id, from) in [(1, OWNER), (2, ADMIN), (3, LISTED), (4, MEMBER)] {
        e.handle(&sent(id, from, json!({"text":"110"})), AT).await?;
        e.handle(
            &edited(10 + id, id, from, AT, AT + 5, json!({"text":"111"})),
            AT + 5,
        )
        .await?;
    }
    assert!(!queued(&e, 1).await? && !queued(&e, 2).await? && !queued(&e, 3).await?);
    assert!(queued(&e, 4).await?);
    // An anonymous administrator, posting as the group.
    let anonymous = json!({"text":"公告","sender_chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":{"id":1_087_968_824,"is_bot":true,"first_name":"Group"}});
    e.handle(&sent(5, 1_087_968_824, anonymous.clone()), AT)
        .await?;
    let mut changed = anonymous;
    changed["text"] = json!("公告（更新）");
    e.handle(&edited(15, 5, 1_087_968_824, AT, AT + 5, changed), AT + 5)
        .await?;
    assert!(!queued(&e, 5).await?);
    // The 白名單 passes by only while its cleanup switch says so.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![LISTED],
            exempt_cleanup: false,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &edited(16, 3, LISTED, AT, AT + 50, json!({"text":"112"})),
        AT + 50,
    )
    .await?;
    assert_eq!(due(&e, 3).await?, Some(AT + 50));
    Ok(())
}

#[tokio::test]
async fn bots_inline_bots_and_the_linked_channel_are_left_alone() -> Result<()> {
    let (e, _) = setup().await?;
    switch_on(&e).await?;
    // A bot's answer written out bit by bit (a guest bot's, say).
    let bot = json!({"text":"思考中","from":{"id":555,"is_bot":true,"first_name":"AI"}});
    e.handle(&sent(1, 555, bot.clone()), AT).await?;
    let mut answer = bot;
    answer["text"] = json!("答案是 42");
    e.handle(&edited(11, 1, 555, AT, AT + 3, answer), AT + 3)
        .await?;
    // A vote sent through an inline bot, counted by that bot.
    let vote = |count: &str| json!({"text":format!("投票 {count}"),"via_bot":{"id":556,"is_bot":true,"first_name":"Vote"}});
    e.handle(&sent(2, MEMBER, vote("0")), AT).await?;
    e.handle(&edited(12, 2, MEMBER, AT, AT + 3, vote("1")), AT + 3)
        .await?;
    // The linked channel's post, edited in the channel.
    let post = |text: &str| {
        json!({"text":text,"is_automatic_forward":true,
            "sender_chat":{"id":-1_005_550_000_001_i64,"type":"channel","title":"頻道"},
            "from":{"id":777_000,"is_bot":false,"first_name":"Telegram"}})
    };
    e.handle(&sent(3, 777_000, post("新帖")), AT).await?;
    e.handle(
        &edited(13, 3, 777_000, AT, AT + 3, post("新帖（改）")),
        AT + 3,
    )
    .await?;
    assert!(!queued(&e, 1).await? && !queued(&e, 2).await? && !queued(&e, 3).await?);
    Ok(())
}

#[tokio::test]
async fn old_unknown_and_earlier_messages_are_left_alone() -> Result<()> {
    let (e, _) = setup().await?;
    switch_on(&e).await?;
    // Past what a bot may delete (47 hours 50 minutes), and just within.
    e.handle(
        &sent_at(1, MEMBER, AT - WINDOW - 60, json!({"text":"舊"})),
        AT,
    )
    .await?;
    e.handle(
        &sent_at(2, MEMBER, AT - WINDOW + 60, json!({"text":"舊"})),
        AT,
    )
    .await?;
    e.handle(
        &edited(11, 1, MEMBER, AT - WINDOW - 60, AT, json!({"text":"新"})),
        AT,
    )
    .await?;
    e.handle(
        &edited(12, 2, MEMBER, AT - WINDOW + 60, AT, json!({"text":"新"})),
        AT,
    )
    .await?;
    assert!(!queued(&e, 1).await?);
    assert!(queued(&e, 2).await?);
    // A message the bot never saw.
    e.handle(
        &edited(13, 3, MEMBER, AT, AT + 5, json!({"text":"新"})),
        AT + 5,
    )
    .await?;
    assert!(!queued(&e, 3).await?);
    // One sent before 1.1 補六十一, with no fingerprint: its first edit is
    // only noted, the next one counts.
    e.handle(&sent(4, MEMBER, json!({"text":"110"})), AT)
        .await?;
    sqlx::query(
        &e.db.sql(
            "UPDATE message_history SET digest='' WHERE tenant=? AND chat_id=? AND message_id=4",
        ),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    e.handle(
        &edited(14, 4, MEMBER, AT, AT + 5, json!({"text":"111"})),
        AT + 5,
    )
    .await?;
    assert!(!queued(&e, 4).await?);
    e.handle(
        &edited(15, 4, MEMBER, AT, AT + 9, json!({"text":"112"})),
        AT + 9,
    )
    .await?;
    assert_eq!(due(&e, 4).await?, Some(AT + 9));
    Ok(())
}

#[tokio::test]
async fn off_keeps_edits_and_turning_it_on_takes_no_earlier_one() -> Result<()> {
    let (e, _) = setup().await?;
    e.handle(&sent(1, MEMBER, json!({"text":"110"})), AT)
        .await?;
    e.handle(
        &edited(2, 1, MEMBER, AT, AT + 5, json!({"text":"111"})),
        AT + 5,
    )
    .await?;
    assert!(!queued(&e, 1).await?);
    switch_on(&e).await?;
    // A reaction later hands the edited message over again: it was edited
    // while the switch was off, and stays.
    e.handle(
        &edited(3, 1, MEMBER, AT, AT + 90, json!({"text":"111"})),
        AT + 90,
    )
    .await?;
    assert!(!queued(&e, 1).await?);
    e.handle(
        &edited(4, 1, MEMBER, AT, AT + 95, json!({"text":"112"})),
        AT + 95,
    )
    .await?;
    assert_eq!(due(&e, 1).await?, Some(AT + 95));
    Ok(())
}

#[tokio::test]
async fn the_page_and_the_dashboard_have_the_switch() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("已编辑消息: ❌"), "{text}");
    assert!(
        text.contains("成员改过内容的消息立刻删除、不通知"),
        "{text}"
    );
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(
        buttons.contains(&format!("s:{CHAT}:delete:edited:true")),
        "{buttons}"
    );
    e.handle(&click(2, &format!("s:{CHAT}:delete:edited:true")), AT)
        .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "delete").await?;
    assert_eq!(stored["edited"], true);
    // The rest of the page is as it was.
    assert_eq!(stored["invite_link"], true);
    let page = e.handle(&click(5, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("已编辑消息: ✅"), "{text}");
    e.handle(&sent(3, MEMBER, json!({"text":"110"})), AT)
        .await?;
    e.handle(
        &edited(4, 3, MEMBER, AT, AT + 5, json!({"text":"111"})),
        AT + 5,
    )
    .await?;
    assert!(queued(&e, 3).await?);
    // The web page draws it from the same field, with its own words.
    let module = gouer::bot::settings::module("delete")?;
    let field = gouer::dashboard::api::settings::schema("zh-TW", &module)
        .into_iter()
        .find(|f| f["key"] == "edited")
        .expect("the field");
    assert_eq!(field["kind"], "bool");
    assert_eq!(field["label"], "刪除已編輯訊息");
    assert!(
        field["help"]
            .as_str()
            .unwrap()
            .contains("管理員和白名單不刪")
    );
    // Turned on, it needs the bot's right to delete messages.
    assert!(gouer::bot::groupcmds::needs_delete(
        "delete",
        &json!({"edited":true})
    ));
    assert!(!gouer::bot::groupcmds::needs_delete("delete", &json!({})));
    Ok(())
}
