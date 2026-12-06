//! The points page's rules from the reference bot (09-27): the group's own
//! check-in word, extra words for the balance and the ranking, a daily cap and
//! a minimum length for message points, and 清空資料 behind a confirmation
//! that expires.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    engagement::points,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const OTHER: i64 = 43;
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
async fn setup(rules: Value) -> Result<Engine> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let e = Engine {
        db,
        api: Arc::new(Api::default()),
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
    e.db.put_settings(&e.scope(CHAT), "points", &rules).await?;
    Ok(e)
}
/// A member typing in the group.
fn said(id: i64, user: i64, text: &str, at: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":at,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":{"id":user,"is_bot":false,"first_name":"M"},"text":text}}))
    .unwrap()
}
fn click_as(id: i64, actor: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":actor,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":actor,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
fn click(id: i64, data: &str) -> Update {
    click_as(id, OWNER, data)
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
/// What the bot says in the group.
fn replies(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter(|x| x.method == "sendMessage" && x.body["chat_id"] == CHAT)
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
async fn stored(e: &Engine) -> Result<Value> {
    e.db.settings(&e.scope(CHAT), "points").await
}
/// The owner sets one field through its input prompt; the prompt it showed.
async fn set(e: &Engine, id: i64, field: &str, text: &str) -> Result<String> {
    let prompt = e
        .handle(&click(id, &format!("f:{CHAT}:points:{field}")), AT)
        .await?;
    let asked = screen(&prompt).body["text"].as_str().unwrap().to_owned();
    let _ = e.handle(&typed(id + 1, text), AT).await;
    Ok(asked)
}

#[tokio::test]
async fn the_check_in_word_and_query_words_are_the_groups_own() -> Result<()> {
    let e = setup(json!({"enabled":true})).await?;
    // Either script checks in by default.
    let said_ = replies(&e.handle(&said(101, MEMBER, "签到", AT), AT).await?);
    assert!(said_.contains("簽到成功"), "{said_}");
    let asked = set(&e, 1, "checkin_keyword", "打卡").await?;
    assert!(
        asked.contains("签到关键词: 簽到") && asked.contains("（1-20 个字符）"),
        "{asked}"
    );
    assert_eq!(stored(&e).await?["checkin_keyword"], "打卡");
    // The old word no longer checks in; the new one does.
    assert!(replies(&e.handle(&said(102, OTHER, "簽到", AT), AT).await?).is_empty());
    let said_ = replies(&e.handle(&said(103, OTHER, " 打卡 ", AT), AT).await?);
    assert!(said_.contains("簽到成功"), "{said_}");
    // Too long, or nothing: refused, the word stays.
    set(&e, 3, "checkin_keyword", &"長".repeat(21)).await?;
    assert_eq!(stored(&e).await?["checkin_keyword"], "打卡");
    // A command is not a word: it would never reach check-in.
    set(&e, 5, "checkin_keyword", "/sign").await?;
    assert_eq!(stored(&e).await?["checkin_keyword"], "打卡");
    set(&e, 7, "checkin_keyword", "-").await?;
    assert_eq!(stored(&e).await?["checkin_keyword"], "-");
    set(&e, 18, "checkin_keyword", "打卡").await?;

    // The balance: 積分, 积分 and jf always; the alias as well until cleared.
    let asked = set(&e, 9, "points_alias", "查分").await?;
    assert!(asked.contains("发送 - 清除"), "{asked}");
    for (id, word) in [(104, "积分"), (105, "積分"), (106, "JF"), (107, "查分")] {
        let said_ = replies(&e.handle(&said(id, MEMBER, word, AT), AT).await?);
        assert!(said_.contains("目前積分："), "{word}: {said_}");
    }
    let page = e
        .handle(&click(11, &format!("m:{CHAT}:points")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("发送\"打卡\"，每日签到获得") && text.contains("发送\"积分\"或\"查分\"查询"),
        "{text}"
    );
    set(&e, 12, "points_alias", "-").await?;
    assert_eq!(stored(&e).await?["points_alias"], "");
    assert!(replies(&e.handle(&said(108, MEMBER, "查分", AT), AT).await?).is_empty());

    // The ranking: 积分排名 in either script, and the alias.
    let said_ = replies(&e.handle(&said(109, MEMBER, "積分排名", AT), AT).await?);
    assert!(said_.starts_with("積分排名"), "{said_}");
    set(&e, 14, "rank_alias", "排行榜").await?;
    let said_ = replies(&e.handle(&said(110, MEMBER, "排行榜", AT), AT).await?);
    assert!(said_.starts_with("積分排名"), "{said_}");
    let page = e
        .handle(&click(16, &format!("m:{CHAT}:points")), AT)
        .await?;
    let buttons = screen(&page).body["reply_markup"].to_string();
    for field in ["points_alias", "rank_alias"] {
        assert!(
            buttons.contains(&format!("f:{CHAT}:points:{field}")),
            "{field}"
        );
    }
    let page = e
        .handle(&click(17, &format!("m:{CHAT}:points:checkin")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("签到关键词: <b>打卡</b>"), "{text}");
    assert!(
        screen(&page).body["reply_markup"]
            .to_string()
            .contains(&format!("f:{CHAT}:points:checkin_keyword"))
    );
    Ok(())
}

#[tokio::test]
async fn message_points_stop_at_the_daily_cap_and_skip_short_messages() -> Result<()> {
    let e = setup(json!({"enabled":true,"message_points":3})).await?;
    let asked = set(&e, 1, "message_daily_cap", "10").await?;
    assert!(asked.contains("（0-500，0 表示不限）"), "{asked}");
    set(&e, 3, "min_length", "5").await?;
    set(&e, 5, "min_length", "501").await?;
    let rules = stored(&e).await?;
    assert_eq!(
        (
            rules["message_daily_cap"].clone(),
            rules["min_length"].clone()
        ),
        (json!(10), json!(5))
    );
    // Points land in today's ledger (the wall clock), so this runs now.
    let now = gouer::db::now();
    let scope = e.scope(CHAT);
    e.handle(&said(101, MEMBER, "嗨嗨", now), now).await?;
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 0);
    for id in 102..=106 {
        e.handle(&said(id, MEMBER, "今天天氣很好", now), now)
            .await?;
    }
    // 3 + 3 + 3, then the 1 left of the cap, then nothing.
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 10);
    // Another member has their own cap.
    e.handle(&said(107, OTHER, "今天天氣很好", now), now)
        .await?;
    assert_eq!(points::balance(&e.db, &scope, OTHER).await?, 3);
    let page = e
        .handle(&click(7, &format!("m:{CHAT}:points:message")), AT)
        .await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("每日获取上限: 10 积分") && text.contains("最小字数限制: 5"),
        "{text}"
    );
    let buttons = screen(&page).body["reply_markup"].to_string();
    for field in ["message_daily_cap", "min_length"] {
        assert!(
            buttons.contains(&format!("f:{CHAT}:points:{field}")),
            "{field}"
        );
    }
    // Off again (0): no cap, any length.
    set(&e, 8, "message_daily_cap", "0").await?;
    set(&e, 10, "min_length", "0").await?;
    e.handle(&said(108, MEMBER, "嗨", now), now).await?;
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 13);
    Ok(())
}

#[tokio::test]
async fn clearing_points_needs_a_fresh_confirmation_and_keeps_the_settings() -> Result<()> {
    let e = setup(json!({"enabled":true,"checkin_points":7})).await?;
    let scope = e.scope(CHAT);
    points::adjust(&e.db, &scope, MEMBER, 20, "admin:1", "admin").await?;
    points::adjust(&e.db, &scope, OTHER, 5, "admin:2", "admin").await?;
    let page = e.handle(&click(1, &format!("m:{CHAT}:points")), AT).await?;
    assert!(
        screen(&page).body["reply_markup"]
            .to_string()
            .contains(&format!("\"ptclear:{CHAT}\""))
    );
    let warning = e.handle(&click(2, &format!("ptclear:{CHAT}")), AT).await?;
    let text = screen(&warning).body["text"].as_str().unwrap().to_owned();
    assert!(text.contains("不可恢复"), "{text}");
    let buttons = screen(&warning).body["reply_markup"].to_string();
    assert!(
        buttons.contains(&format!("ptclear:{CHAT}:{AT}"))
            && buttons.contains(&format!("m:{CHAT}:points")),
        "{buttons}"
    );
    // A member cannot, and a stale confirmation does nothing.
    assert!(
        e.handle(&click_as(3, MEMBER, &format!("ptclear:{CHAT}:{AT}")), AT)
            .await
            .is_err()
    );
    assert!(
        e.handle(&click(4, &format!("ptclear:{CHAT}:{AT}")), AT + 301)
            .await
            .is_err()
    );
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 20);
    let done = e
        .handle(&click(5, &format!("ptclear:{CHAT}:{AT}")), AT + 30)
        .await?;
    // Acknowledged at pickup, so the count heads the points page instead of
    // a second answer that would never show (09-28 按鈕提示).
    assert!(
        done.iter().all(|x| x.method != "answerCallbackQuery"),
        "{done:?}"
    );
    let text = screen(&done).body["text"].as_str().unwrap();
    assert!(text.starts_with("✅ 已清空 2 位成员的积分。"), "{text}");
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 0);
    assert_eq!(points::balance(&e.db, &scope, OTHER).await?, 0);
    let left: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM point_entries WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(left, 0);
    let audited: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND chat_id=? AND action='points_cleared'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audited, 1);
    // The settings stay, and a member can check in again today.
    assert_eq!(stored(&e).await?["checkin_points"], 7);
    let said_ = replies(&e.handle(&said(101, MEMBER, "簽到", AT), AT).await?);
    assert!(said_.contains("簽到成功"), "{said_}");
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R63) ------------------------------------------

/// A member with a name and an @username typing in the group.
fn said_by(id: i64, user: Value, text: &str, entities: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":user,"text":text,"entities":entities}}))
    .unwrap()
}

#[tokio::test]
async fn with_points_off_the_commands_say_so_and_the_words_are_chat() -> Result<()> {
    let e = setup(json!({"enabled":false})).await?;
    for (id, command) in [
        (1, "/points"),
        (2, "/points_rank"),
        (3, "/sign"),
        (4, "/sign@test_bot"),
    ] {
        let effects = e.handle(&said(id, MEMBER, command, AT), AT).await?;
        let notice = effects
            .iter()
            .find(|x| x.method == "sendMessage")
            .unwrap_or_else(|| panic!("{command}: {effects:?}"));
        assert_eq!(notice.body["text"], "本群尚未開啟積分功能。", "{command}");
        assert_eq!(notice.body["_after_send"]["delete_after"], 15);
    }
    // The words are ordinary chat (積分 and jf answered 0 before).
    for (id, word) in [(5, "积分"), (6, "jf"), (7, "积分排名"), (8, "簽到")] {
        assert!(
            replies(&e.handle(&said(id, MEMBER, word, AT), AT).await?).is_empty(),
            "{word}"
        );
    }
    // A manager's change is not made either; a member's is not theirs to make.
    let effects = e.handle(&said(9, OWNER, "/points 5", AT), AT).await?;
    assert!(
        replies(&effects).contains("本群尚未开启积分功能"),
        "{effects:?}"
    );
    assert!(
        e.handle(&said(10, MEMBER, "/points 5", AT), AT)
            .await
            .is_err()
    );
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OWNER).await?, 0);
    assert!(points::ranking(&e.db, &e.scope(CHAT)).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_ranking_and_points_name_members_and_an_empty_ranking_says_so() -> Result<()> {
    // No points for posting here: only the adjustments below count.
    let e = setup(json!({"enabled":true,"message_points":0})).await?;
    // Nobody has points yet: 暂无数据, not a bare title.
    for (id, text) in [(1, "/points_rank"), (2, "积分排名")] {
        let said_ = replies(&e.handle(&said(id, OWNER, text, AT), AT).await?);
        assert_eq!(said_, "积分排名\n暂无数据", "{text}");
    }
    // Names as last seen, escaped, in their own script (a Simplified reader
    // still sees 陳曉華), with the id.
    let chen = json!({"id":MEMBER,"is_bot":false,"first_name":"陳曉華","last_name":"<b>"});
    e.handle(&said_by(3, chen.clone(), "你好", json!([])), AT)
        .await?;
    points::adjust(&e.db, &e.scope(CHAT), MEMBER, 7, "t1", "admin").await?;
    points::adjust(&e.db, &e.scope(CHAT), OTHER, 3, "t2", "admin").await?;
    let effects = e.handle(&said(4, OWNER, "/points_rank", AT), AT).await?;
    let said_ = replies(&effects);
    assert_eq!(
        said_,
        "积分排名\n1. 陳曉華 &lt;b&gt; · <code>42</code>：7\n2. 43 · <code>43</code>：3\n3. M · <code>2</code>：0",
        "{said_}"
    );
    assert_eq!(effects[0].body["parse_mode"], "HTML");
    // /points: the member by name, as a link to them.
    let effects = e
        .handle(&said_by(5, chen, "/points", json!([])), AT)
        .await?;
    assert_eq!(
        replies(&effects),
        "使用者 <a href=\"tg://user?id=42\">陳曉華</a> 積分：7"
    );
    assert_eq!(effects[0].body["parse_mode"], "HTML");
    Ok(())
}

#[tokio::test]
async fn points_take_a_member_named_by_username() -> Result<()> {
    let e = setup(json!({"enabled":true,"message_points":0})).await?;
    // The member has been seen, with their @username.
    let other = json!({"id":OTHER,"is_bot":false,"first_name":"Other","username":"other_member"});
    e.handle(&said_by(1, other, "hi", json!([])), AT).await?;
    let owner = json!({"id":OWNER,"is_bot":false,"first_name":"O"});
    let mention = json!([{"type":"mention","offset":8,"length":13}]);
    // As the reference bot's page writes it: /points @username 100.
    let effects = e
        .handle(
            &said_by(
                2,
                owner.clone(),
                "/points @other_member 100",
                mention.clone(),
            ),
            AT,
        )
        .await?;
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OTHER).await?, 100);
    assert!(
        replies(&effects).contains("<a href=\"tg://user?id=43\">Other</a> 积分：100"),
        "{effects:?}"
    );
    e.handle(
        &said_by(
            3,
            owner.clone(),
            "/points @other_member -30",
            mention.clone(),
        ),
        AT,
    )
    .await?;
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OTHER).await?, 70);
    // Anyone may look a member up by name; only managers change points.
    let member = json!({"id":MEMBER,"is_bot":false,"first_name":"M"});
    let effects = e
        .handle(
            &said_by(4, member.clone(), "/points @other_member", mention.clone()),
            AT,
        )
        .await?;
    assert!(replies(&effects).contains("積分：70"), "{effects:?}");
    assert!(
        e.handle(&said_by(5, member, "/points @other_member 5", mention), AT)
            .await
            .is_err()
    );
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OTHER).await?, 70);
    // The amount before the name reads the same (it was dropped, and the
    // balance shown as if nothing had been asked).
    let effects = e
        .handle(
            &said_by(
                7,
                owner.clone(),
                "/points 25 @other_member",
                json!([{"type":"mention","offset":11,"length":13}]),
            ),
            AT,
        )
        .await?;
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OTHER).await?, 95);
    assert!(replies(&effects).contains("积分：95"), "{effects:?}");
    // One amount, wherever it is written.
    let error = e
        .handle(
            &said_by(
                8,
                owner.clone(),
                "/points 5 @other_member 5",
                json!([{"type":"mention","offset":10,"length":13}]),
            ),
            AT,
        )
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "too many command arguments");
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), OTHER).await?, 95);
    // Nobody by that name: said.
    let effects = e
        .handle(
            &said_by(
                6,
                owner,
                "/points @nobody_here 5",
                json!([{"type":"mention","offset":8,"length":12}]),
            ),
            AT,
        )
        .await?;
    assert!(
        replies(&effects).contains("找不到 @nobody_here"),
        "{effects:?}"
    );
    Ok(())
}

#[tokio::test]
async fn sign_checks_in_like_the_groups_word() -> Result<()> {
    let e = setup(json!({"enabled":true,"checkin_points":5,"message_points":0})).await?;
    let said_ = replies(&e.handle(&said(1, MEMBER, "/sign", AT), AT).await?);
    assert!(said_.contains("簽到成功，獲得 5 積分"), "{said_}");
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), MEMBER).await?, 5);
    // Once a day, whichever way.
    for (id, text) in [(2, "/sign@test_bot"), (3, "簽到")] {
        let said_ = replies(&e.handle(&said(id, MEMBER, text, AT), AT).await?);
        assert!(said_.contains("今天已簽到"), "{text}: {said_}");
    }
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), MEMBER).await?, 5);
    // In the group's command menu.
    assert!(
        gouer::bot::groupcmds::COMMANDS
            .iter()
            .any(|(command, _, _)| *command == "sign")
    );
    Ok(())
}
