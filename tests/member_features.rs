//! Member features approved 09-26 (batch one): 閃退屏蔽, 群組&成員監聽 and
//! 入群審核, as on the reference bot's pages.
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
    moderation::modlog::{self, Entry},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    bot: Mutex<Value>,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            bot: Mutex::new(json!({"status":"administrator","user":{"id":BOT},
                "can_delete_messages":true,"can_restrict_members":true,
                "can_invite_users":true,"can_pin_messages":true})),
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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(ADMIN) => json!({"status":"administrator","user":{"id":ADMIN},
                    "can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true}),
                Some(BOT) => self.bot.lock().unwrap().clone(),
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
    // The owner has talked to the bot and reads Simplified Chinese.
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn member_change(id: i64, user: Value, old: &str, new: &str, from: i64, date: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":{"id":from,"is_bot":false,"first_name":"F"},"date":date,
        "old_chat_member":{"status":old,"user":user.clone()},
        "new_chat_member":{"status":new,"user":user}}}))
    .unwrap()
}
fn user(id: i64, first: &str, username: &str) -> Value {
    json!({"id":id,"is_bot":false,"first_name":first,"username":username})
}
fn post(id: i64, from: Value, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":from,"text":"hello"});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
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
fn methods(effects: &[Effect], method: &str) -> Vec<Value> {
    effects
        .iter()
        .filter(|e| e.method == method)
        .map(|e| e.body.clone())
        .collect()
}
/// Queued jobs (bodies) whose id contains `part`.
async fn jobs(e: &Engine, part: &str) -> Result<Vec<Value>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        &e.db
            .sql("SELECT body,due_at FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY id"),
    )
    .bind(&e.tenant)
    .bind(format!("%{part}%"))
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(b, due)| {
            let mut v: Value = serde_json::from_str(&b).unwrap();
            v["_due"] = json!(due);
            v
        })
        .collect())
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
async fn members_who_leave_right_after_joining_are_banned_only_when_on() -> Result<()> {
    let (e, _) = setup().await?;
    let quick = |id: i64, joined: i64, left: i64, remover: i64| {
        let e = &e;
        async move {
            let who = user(id, "Quick", "");
            e.handle(
                &member_change(id * 10, who.clone(), "left", "member", id, joined),
                joined,
            )
            .await?;
            e.handle(
                &member_change(id * 10 + 1, who, "member", "left", remover, left),
                left,
            )
            .await
        }
    };
    // Off by default: nothing.
    let effects = quick(101, AT, AT + 60, 101).await?;
    assert!(methods(&effects, "banChatMember").is_empty());
    e.db.put_settings(
        &e.scope(CHAT),
        "quickleave",
        &json!({"enabled":true,"minutes":5,"deduct_invites":true}),
    )
    .await?;
    // Left on their own after two minutes: banned here.
    let effects = quick(102, AT, AT + 120, 102).await?;
    assert_eq!(methods(&effects, "banChatMember")[0]["user_id"], 102);
    // Once sent, on the moderation log as the rule's (09-28).
    let ban = effects
        .iter()
        .find(|x| x.method == "banChatMember")
        .unwrap();
    assert_eq!(
        modlog::from_effect(ban),
        Some(Entry::new(0, 102, "ban", "quickleave"))
    );
    // After ten minutes, or removed by an admin: not a quick leave.
    assert!(methods(&quick(103, AT, AT + 600, 103).await?, "banChatMember").is_empty());
    assert!(methods(&quick(104, AT, AT + 60, ADMIN).await?, "banChatMember").is_empty());
    // The service message for the same leave does not ban twice.
    let service = post(
        1050,
        user(102, "Quick", ""),
        json!({"left_chat_member":{"id":102,"is_bot":false,"first_name":"Quick"}}),
    );
    let effects = e.handle(&service, AT + 121).await?;
    assert!(methods(&effects, "banChatMember").is_empty());
    let audited: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='quickleave_banned'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audited, 1);
    Ok(())
}

#[tokio::test]
async fn name_and_username_changes_are_announced_where_watched() -> Result<()> {
    let (e, _) = setup().await?;
    // Not watched: nothing is even remembered.
    e.handle(&post(1, user(MEMBER, "Alice", "alice_a"), json!({})), AT)
        .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "memberwatch",
        &json!({"watch_name":true,"watch_username":true}),
    )
    .await?;
    // First message while watched: remembered, nothing to compare.
    e.handle(&post(2, user(MEMBER, "Alice", "alice_a"), json!({})), AT)
        .await?;
    assert!(jobs(&e, ":renamed:").await?.is_empty());
    // A new name and username: one notice with both.
    e.handle(
        &post(3, user(MEMBER, "Alice <B>", "alice_b"), json!({})),
        AT + 5,
    )
    .await?;
    let notices = jobs(&e, ":renamed:").await?;
    assert_eq!(notices.len(), 1);
    let text = notices[0]["body"]["text"].as_str().unwrap();
    assert!(text.contains("Alice → Alice &lt;B&gt;"), "{text}");
    assert!(text.contains("@alice_a → @alice_b"), "{text}");
    // Deleted a minute after it lands (10-05), settings stored before that
    // was a setting included.
    assert_eq!(notices[0]["body"]["_after_send"]["delete_after"], 60);
    // Unchanged: no new notice.
    e.handle(
        &post(4, user(MEMBER, "Alice <B>", "alice_b"), json!({})),
        AT + 9,
    )
    .await?;
    assert_eq!(jobs(&e, ":renamed:").await?.len(), 1);
    // The linked channel's automatic forwards are unpinned shortly after.
    e.db.put_settings(
        &e.scope(CHAT),
        "memberwatch",
        &json!({"watch_name":true,"unpin_channel":true}),
    )
    .await?;
    e.handle(
        &post(
            5,
            json!({"id":777000,"is_bot":false,"first_name":"Telegram"}),
            json!({"is_automatic_forward":true}),
        ),
        AT + 20,
    )
    .await?;
    let unpins = jobs(&e, ":unpin-forward:").await?;
    assert_eq!(unpins.len(), 1);
    assert_eq!(unpins[0]["method"], "unpinChatMessage");
    assert_eq!(unpins[0]["body"]["message_id"], 5);
    assert_eq!(unpins[0]["_due"], AT + 23);
    Ok(())
}

/// The user 10-05: the change's notice 「也要有定時刪除的功能。一樣走同樣的
/// UI 處理，預設是一分鐘後刪除。可以自定時間。」 The page has the usual
/// times and a typed one; 否 keeps the notice as every notice was kept.
#[tokio::test]
async fn a_profile_change_notice_is_deleted_after_the_groups_time() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "memberwatch", &json!({"watch_name":true}))
        .await?;
    let typed = |id: i64, text: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"O"},
            "text":text}}))
        .unwrap()
    };
    // The latest notice's deletion time, `None` when it is kept.
    let latest = |notices: Vec<Value>| -> Option<i64> {
        notices.last().unwrap()["body"]["_after_send"]["delete_after"].as_i64()
    };
    let page = e
        .handle(&click(1, &format!("m:{CHAT}:memberwatch")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(text.contains("变更提醒自动删除: 发出后 1 分"), "{text}");
    for data in [
        format!("p:{CHAT}:memberwatch:notice_after:0"),
        format!("p:{CHAT}:memberwatch:notice_after:60"),
        format!("p:{CHAT}:memberwatch:notice_after:300"),
        format!("p:{CHAT}:memberwatch:notice_after:600"),
        format!("f:{CHAT}:memberwatch:notice_after"),
    ] {
        assert!(
            buttons.contains(&format!("\"{data}\"")),
            "{data}: {buttons}"
        );
    }
    assert!(
        buttons.contains("✅ 1分") && buttons.contains("自定义删除时间"),
        "{buttons}"
    );

    e.handle(&post(2, user(MEMBER, "Alice", "a"), json!({})), AT)
        .await?;
    e.handle(&post(3, user(MEMBER, "Bob", "a"), json!({})), AT)
        .await?;
    assert_eq!(latest(jobs(&e, ":renamed:").await?), Some(60));
    // 否: the notice stays.
    e.handle(
        &click(4, &format!("p:{CHAT}:memberwatch:notice_after:0")),
        AT,
    )
    .await?;
    e.handle(&post(5, user(MEMBER, "Carol", "a"), json!({})), AT)
        .await?;
    let notices = jobs(&e, ":renamed:").await?;
    assert_eq!((notices.len(), latest(notices)), (2, None));
    // A time typed to the second.
    e.handle(&click(6, &format!("f:{CHAT}:memberwatch:notice_after")), AT)
        .await?;
    e.handle(&typed(7, "1分30秒"), AT).await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "memberwatch").await?;
    assert_eq!(stored["notice_after"], 90);
    e.handle(&post(8, user(MEMBER, "Dave", "a"), json!({})), AT)
        .await?;
    assert_eq!(latest(jobs(&e, ":renamed:").await?), Some(90));
    let page = e
        .handle(&click(9, &format!("m:{CHAT}:memberwatch")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(
        text.contains("变更提醒自动删除: 发出后 1 分 30 秒"),
        "{text}"
    );
    assert!(buttons.contains("✅ ✏️ 自定义（1 分 30 秒）"), "{buttons}");
    // Past the longest delay a deletion can wait: refused, the time stays.
    e.handle(
        &click(10, &format!("f:{CHAT}:memberwatch:notice_after")),
        AT,
    )
    .await?;
    assert!(e.handle(&typed(11, "49小時"), AT).await.is_err());
    let stored: Value = e.db.settings(&e.scope(CHAT), "memberwatch").await?;
    assert_eq!(stored["notice_after"], 90);
    Ok(())
}

#[tokio::test]
async fn join_requests_meeting_a_condition_are_approved_and_the_rest_wait_go_or_answer()
-> Result<()> {
    // 09-30: 入群審核 went into 入群驗證. Its conditions are the verification's
    // automatic-pass checks, and 「不满足时」 is 入群申请不满足条件时.
    let (e, _) = setup().await?;
    let request = |id: i64, username: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"chat_join_request":{
            "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
            "from":{"id":id,"is_bot":false,"first_name":"R","username":username},
            "user_chat_id":id,"date":AT}}))
        .unwrap()
    };
    let verification = |fallback: &str| json!({"enabled":true,"auto_pass":true,"auto_four_char":true,"request_fallback":fallback});
    e.db.put_settings(&e.scope(CHAT), "verification", &verification("keep"))
        .await?;
    // A four-letter username meets the condition: approved.
    e.handle(&request(201, "abcd"), AT).await?;
    let approvals = jobs(&e, ":approve:").await?;
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0]["method"], "approveChatJoinRequest");
    assert_eq!(approvals[0]["body"]["user_id"], 201);
    let challenged = |user: i64| {
        let e = &e;
        async move {
            let n: i64 = sqlx::query_scalar(&e.db.sql(
                "SELECT COUNT(*) FROM verifications WHERE tenant=? AND chat_id=? AND user_id=? AND body<>'{}'",
            ))
            .bind(&e.tenant)
            .bind(CHAT)
            .bind(user)
            .fetch_one(&e.db.pool)
            .await?;
            anyhow::Ok(n)
        }
    };
    // Otherwise: left for the admins (nothing sent, no question) …
    let effects = e.handle(&request(202, "longername"), AT).await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(jobs(&e, ":approve:").await?.len(), 1);
    assert_eq!(challenged(202).await?, 0);
    // … declined when so set …
    e.db.put_settings(&e.scope(CHAT), "verification", &verification("decline"))
        .await?;
    let effects = e.handle(&request(203, "longername"), AT).await?;
    assert_eq!(
        methods(&effects, "declineChatJoinRequest")[0]["user_id"],
        203
    );
    assert_eq!(challenged(203).await?, 0);
    // … or, the default, asked in private as any member.
    e.db.put_settings(&e.scope(CHAT), "verification", &verification("challenge"))
        .await?;
    e.handle(&request(204, "longername"), AT).await?;
    assert_eq!(challenged(204).await?, 1);
    assert_eq!(jobs(&e, ":approve:").await?.len(), 1);
    let decisions: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND action='join_request_fallback' ORDER BY user_id",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(decisions.len(), 2, "{decisions:?}");
    assert!(decisions[0].contains("keep") && decisions[1].contains("decline"));
    Ok(())
}

#[tokio::test]
async fn join_requests_wait_for_the_admins_when_review_and_verification_are_off() -> Result<()> {
    // 09-27: a group with 「加入需管理員批准」 had every request approved by the
    // bot while neither 入群審核 nor 入群驗證 was on.
    let (e, api) = setup().await?;
    let request: Update = serde_json::from_value(json!({"update_id":301,"chat_join_request":{
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":user(301, "R", "longername"),"user_chat_id":301,"date":AT}}))?;
    let effects = e.handle(&request, AT).await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert!(jobs(&e, ":approve:").await?.is_empty());
    let left: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND user_id=301 AND action='join_request_left'",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(left, 1);
    // An administrator approves it in Telegram: the member arrives as usual,
    // with no challenge.
    let effects = e
        .handle(
            &member_change(
                302,
                user(301, "R", "longername"),
                "left",
                "member",
                ADMIN,
                AT + 60,
            ),
            AT + 60,
        )
        .await?;
    assert!(methods(&effects, "restrictChatMember").is_empty());
    assert!(methods(&effects, "approveChatJoinRequest").is_empty());
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(m, _)| m != "approveChatJoinRequest" && m != "declineChatJoinRequest")
    );
    // With 入群驗證 on, the request still gets its challenge.
    e.db.put_settings(&e.scope(CHAT), "verification", &json!({"enabled":true}))
        .await?;
    let request: Update = serde_json::from_value(json!({"update_id":303,"chat_join_request":{
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":user(304, "S", "othername"),"user_chat_id":304,"date":AT + 120}}))?;
    e.handle(&request, AT + 120).await?;
    let challenged: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM verifications WHERE tenant=? AND chat_id=? AND user_id=304 AND body<>'{}'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(challenged, 1);
    assert!(jobs(&e, ":approve:").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn pages_follow_the_reference_and_switching_on_checks_the_bot_rights() -> Result<()> {
    let (e, api) = setup().await?;
    // The main panel offers the two entries; 入群審核 went into 入群驗證
    // (09-30, the 业主「把入群审核框去掉」).
    let panel = e.handle(&click(1, &format!("manage:{CHAT}")), AT).await?;
    let buttons = screen(&panel).body["reply_markup"].to_string();
    for entry in [":quickleave", ":memberwatch"] {
        assert!(buttons.contains(entry), "{entry}");
    }
    assert!(!buttons.contains(":joinreview"), "{buttons}");
    // Its old button opens its conditions there.
    let page = e
        .handle(&click(2, &format!("m:{CHAT}:joinreview")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    let buttons = screen(&page).body["reply_markup"].to_string();
    assert!(
        text.contains("入群验证 · 更多")
            && text.contains("入群申请不满足条件时: 私聊出题验证，答对才批准"),
        "{text}"
    );
    for label in ["四字用户名", "+888", "Hold 认证", "Pepe"] {
        assert!(buttons.contains(label), "{label}: {buttons}");
    }
    for choice in ["challenge", "keep", "decline"] {
        assert!(
            buttons.contains(&format!("s:{CHAT}:verification:request_fallback:{choice}")),
            "{choice}: {buttons}"
        );
    }
    // Declining with no condition on is said to decline everyone (the page
    // is redrawn in place before the click returns, so it is opened again).
    e.handle(
        &click(
            3,
            &format!("s:{CHAT}:verification:request_fallback:decline:more"),
        ),
        AT,
    )
    .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(stored["request_fallback"], "decline");
    let page = e
        .handle(&click(8, &format!("m:{CHAT}:verification:more")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("入群申请会全部被拒绝"), "{text}");
    let page = e
        .handle(&click(4, &format!("m:{CHAT}:quickleave")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("进群后 5 分钟内主动退群"), "{text}");
    let page = e
        .handle(&click(5, &format!("m:{CHAT}:memberwatch")), AT)
        .await?;
    assert!(
        screen(&page).body["reply_markup"]
            .to_string()
            .contains(&format!("members:{CHAT}:0")),
        "the member list stays one tap away"
    );
    // Switching on needs the bot's right: the ban right for 閃退屏蔽.
    *api.bot.lock().unwrap() =
        json!({"status":"administrator","user":{"id":BOT},"can_delete_messages":true});
    e.handle(&click(6, &format!("s:{CHAT}:quickleave:enabled:true")), AT)
        .await
        .ok();
    let stored: Value = e.db.settings(&e.scope(CHAT), "quickleave").await?;
    assert_ne!(stored["enabled"], true);
    // With the right, it switches on.
    *api.bot.lock().unwrap() = json!({"status":"administrator","user":{"id":BOT},
        "can_restrict_members":true,"can_invite_users":true});
    e.handle(&click(7, &format!("s:{CHAT}:quickleave:enabled:true")), AT)
        .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "quickleave").await?;
    assert_eq!(stored["enabled"], true);
    Ok(())
}
