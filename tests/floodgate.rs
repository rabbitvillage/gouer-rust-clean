//! 防洪排隊 (10-01): past a group's threshold newcomers queue, a fixed
//! number answer at once, in order; one group notice names those whose turn
//! it is and their time starts when it arrives; requests get their place in
//! private and, out of reach, are let in muted; no automatic pass and no
//! welcome each while the queue is on; the inbox leaves room for other chats.
//! Both databases (TEST_DATABASE_URL).
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    db::Database,
    floodgate::{self, queue, worker},
    model::{Effect, Update},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
};

const CHAT: i64 = -1001234567890;
const OWNER: i64 = 1;
const BOT: i64 = 99;
const AT: i64 = 1_800_000_000;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
    /// Member records that differ from the usual ones (see `getChatMember`).
    members: Mutex<HashMap<i64, Value>>,
}
impl Api {
    fn member(&self, id: i64, record: Value) {
        self.members.lock().unwrap().insert(id, record);
    }
    fn sent(&self, method: &str, chat: i64) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == method && b["chat_id"] == chat)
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
                Some(user) if self.members.lock().unwrap().contains_key(&user) => {
                    self.members.lock().unwrap()[&user].clone()
                }
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"甲群",
                "permissions":{"can_send_messages":true,"can_send_photos":true}}),
            "getChatMemberCount" => json!(12),
            "sendMessage" => {
                json!({"message_id":1000 + self.sequence.fetch_add(1, Ordering::SeqCst),
                "date":AT,"chat":{"id":body["chat_id"]}})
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
/// A group with 入群驗證 on (按鈕, answered in private) and the flood queue
/// set to `flood`: a fresh tenant, so each test has its own counts.
async fn setup(flood: Value, verification: Value) -> Result<(Engine, Arc<Api>)> {
    floodgate::enable();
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
    let mut value = settings::defaults("verification")?;
    value["enabled"] = json!(true);
    for (k, v) in verification.as_object().unwrap() {
        value[k] = v.clone();
    }
    e.db.put_settings(&e.scope(CHAT), "verification", &value)
        .await?;
    e.db.put_settings(&e.scope(CHAT), "floodgate", &flood)
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// Three arrivals within a minute start the queue; two answer at once.
fn small() -> Value {
    json!({"slots_private":2,"slots_group":2,"trigger_count":3,"trigger_seconds":60})
}
fn joined(id: i64, user: i64, premium: bool) -> Update {
    let who = json!({"id":user,"first_name":format!("N{user}"),"is_premium":premium});
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":who.clone(),"date":AT,
        "old_chat_member":{"status":"left","user":who.clone()},
        "new_chat_member":{"status":"member","user":who}}}))
    .unwrap()
}
/// `user` let in by `by` (the bot approving a request, or an administrator).
fn let_in(id: i64, user: i64, by: i64, at: i64) -> Update {
    let who = json!({"id":user,"first_name":format!("N{user}")});
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":{"id":by,"first_name":"B"},"date":at,
        "old_chat_member":{"status":"left","user":who.clone()},
        "new_chat_member":{"status":"member","user":who}}}))
    .unwrap()
}
fn request(id: i64, user: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_join_request":{
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
        "from":{"id":user,"first_name":format!("R{user}")},"date":AT,"user_chat_id":user}}))
    .unwrap()
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"P"},"text":text}}))
    .unwrap()
}
fn said(id: i64, from: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":{"id":from,"first_name":"P"},"text":"hello"}}))
    .unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("c{id}"),
        "from":{"id":from,"first_name":"P"},"data":data,
        "message":{"message_id":7,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"question"}}}),
    )
    .unwrap()
}
async fn dispatch(e: &Engine, update: &Update, at: i64) -> Result<Vec<Effect>> {
    e.db.receive(&e.tenant, update).await?;
    let effects = e.handle(update, at).await?;
    e.db.complete_update(&e.tenant, update.update_id, &effects)
        .await?;
    pump(e, at).await?;
    Ok(effects)
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..500 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("job queue did not become idle")
}
/// Queue rows: user, state, kind.
async fn rows(e: &Engine) -> Result<Vec<(i64, String, String)>> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT user_id,state,kind FROM flood_queue WHERE tenant=? AND chat_id=? ORDER BY seq",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?)
}
/// A member's challenge: its nonce, state and expiry.
async fn challenge(e: &Engine, user: i64) -> Result<Option<(String, String, i64)>> {
    let row: Option<(String, String, i64)> = sqlx::query_as(&e.db.sql(
        "SELECT body,state,expires_at FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .fetch_optional(&e.db.pool)
    .await?;
    Ok(row.map(|(body, state, expires)| {
        let body: Value = serde_json::from_str(&body).unwrap();
        (body["nonce"].as_str().unwrap().to_owned(), state, expires)
    }))
}
/// The texts sent to `chat`, in order.
fn texts(api: &Api, chat: i64) -> Vec<String> {
    api.sent("sendMessage", chat)
        .iter()
        .map(|b| b["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}
fn gates(api: &Api) -> usize {
    api.sent("sendMessage", CHAT)
        .iter()
        .filter(|b| b.to_string().contains("start=v_"))
        .count()
}

#[tokio::test]
async fn below_the_threshold_newcomers_go_the_usual_way() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for n in 0..2 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    assert!(rows(&e).await?.is_empty());
    assert_eq!(gates(&api), 2, "each gets the usual notice with its link");
    assert_eq!(challenge(&e, 100).await?.unwrap().1, "pending");
    Ok(())
}

#[tokio::test]
async fn past_the_threshold_newcomers_wait_muted_and_take_turns_by_places() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for n in 0..5 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    // The first two the usual way; the third crossed the threshold.
    assert_eq!(gates(&api), 2);
    let queued = rows(&e).await?;
    assert_eq!(
        queued,
        (102..105)
            .map(|u| (u, "waiting".to_owned(), "direct".to_owned()))
            .collect::<Vec<_>>()
    );
    for user in 102..105 {
        assert!(challenge(&e, user).await?.is_none(), "{user} waits");
        assert!(
            api.sent("restrictChatMember", CHAT)
                .iter()
                .any(|b| b["user_id"] == user && b["permissions"]["can_send_messages"] == false),
            "{user} muted while waiting"
        );
    }
    // Two places: the two oldest start, with no notice of their own.
    worker::round_once(&e, CHAT, AT).await?;
    assert_eq!(
        rows(&e).await?,
        vec![
            (102, "active".into(), "direct".into()),
            (103, "active".into(), "direct".into()),
            (104, "waiting".into(), "direct".into()),
        ]
    );
    assert_eq!(gates(&api), 2);
    let (_, state, expires) = challenge(&e, 102).await?.unwrap();
    assert_eq!(state, "pending");
    assert_eq!(
        expires,
        AT + 120 + worker::NOTICE_GRACE,
        "until the notice arrives"
    );
    // One notice names both, counts the one waiting, links to the queue.
    pump(&e, AT + 5).await?;
    let notices: Vec<Value> = api
        .sent("sendMessage", CHAT)
        .into_iter()
        .filter(|b| b.to_string().contains("start=fq_"))
        .collect();
    assert_eq!(notices.len(), 1);
    let text = notices[0]["text"].as_str().unwrap();
    assert!(
        text.contains("tg://user?id=102") && text.contains("tg://user?id=103"),
        "{text}"
    );
    assert!(!text.contains("tg://user?id=104"), "{text}");
    assert!(text.contains("1 人排"), "{text}");
    // Their time counts from its arrival.
    assert_eq!(challenge(&e, 102).await?.unwrap().2, AT + 5 + 120);
    assert_eq!(challenge(&e, 103).await?.unwrap().2, AT + 5 + 120);
    // A waiting member's message goes, as one under verification does.
    let effects = dispatch(&e, &said(50, 104), AT + 6).await?;
    assert!(effects.iter().any(|x| x.method == "deleteMessage"));
    Ok(())
}

#[tokio::test]
async fn one_finishing_lets_the_next_start_and_the_button_asks_or_tells_the_place() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for n in 0..5 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 5).await?;
    // Waiting: the button tells the place, and the member can now be written to.
    let told = dispatch(&e, &private(60, 104, &format!("/start fq_{CHAT}")), AT + 6).await?;
    let hint = told[0].body["text"].as_str().unwrap().to_owned();
    assert!(hint.contains(" 0 人"), "{hint}");
    // Whose turn it is gets the question.
    let asked = dispatch(&e, &private(61, 102, &format!("/start fq_{CHAT}")), AT + 7).await?;
    let data = asked[0].body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(data.starts_with(&format!("v:{CHAT}:102:")), "{data}");
    dispatch(&e, &click(62, 102, &data), AT + 8).await?;
    assert_eq!(challenge(&e, 102).await?.unwrap().1, "released");
    // The place frees up: the next starts; it opened the bot, so it is asked
    // in private at once and named by no notice.
    worker::round_once(&e, CHAT, AT + 9).await?;
    assert_eq!(
        rows(&e).await?,
        vec![
            (102, "done".into(), "direct".into()),
            (103, "active".into(), "direct".into()),
            (104, "active".into(), "direct".into()),
        ]
    );
    pump(&e, AT + 9).await?;
    let questions = api.sent("sendMessage", 104);
    assert!(
        questions
            .iter()
            .any(|b| b.to_string().contains(&format!("v:{CHAT}:104:"))),
        "{questions:?}"
    );
    assert_eq!(challenge(&e, 104).await?.unwrap().2, AT + 9 + 120);
    Ok(())
}

#[tokio::test]
async fn requests_get_their_place_and_are_asked_in_turn() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for n in 0..5 {
        dispatch(&e, &request(n + 1, 200 + n), AT).await?;
    }
    // Two asked at once the usual way, three queued.
    assert_eq!(
        rows(&e)
            .await?
            .into_iter()
            .map(|(u, _, k)| (u, k))
            .collect::<Vec<_>>(),
        vec![
            (202, "request".into()),
            (203, "request".into()),
            (204, "request".into())
        ]
    );
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 2).await?;
    // Their turn: the question in private, the time from its arrival.
    for user in [202, 203] {
        assert!(
            api.sent("sendMessage", user)
                .iter()
                .any(|b| b.to_string().contains(&format!("v:{CHAT}:{user}:"))),
            "{user}"
        );
        assert_eq!(challenge(&e, user).await?.unwrap().2, AT + 2 + 120);
    }
    // Waiting: its place, once, with the button that keeps it reachable.
    let place = texts(&api, 204);
    assert_eq!(place.len(), 1, "{place:?}");
    assert!(place[0].contains("第 1 位"), "{}", place[0]);
    worker::round_once(&e, CHAT, AT + 3).await?;
    pump(&e, AT + 3).await?;
    assert_eq!(texts(&api, 204).len(), 1, "told once");
    Ok(())
}

#[tokio::test]
async fn a_request_out_of_reach_is_muted_let_in_and_waits_in_the_group() -> Result<()> {
    let (e, api) = setup(
        json!({"slots_private":1,"slots_group":1,"trigger_count":2,"trigger_seconds":60}),
        json!({}),
    )
    .await?;
    for n in 0..4 {
        dispatch(&e, &request(n + 1, 300 + n), AT).await?;
    }
    // 301 answers (the one place); 302 and 303 wait and never open the bot.
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 1).await?;
    let late = AT + worker::REACH_BY;
    worker::round_once(&e, CHAT, late).await?;
    let kinds: Vec<(i64, String, String)> = rows(&e).await?;
    assert!(
        kinds.contains(&(302, "waiting".into(), "converted".into())),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&(303, "waiting".into(), "converted".into())),
        "{kinds:?}"
    );
    pump(&e, late).await?;
    for user in [302, 303] {
        let calls = api.calls.lock().unwrap().clone();
        let muted = calls.iter().position(|(m, b)| {
            m == "restrictChatMember"
                && b["user_id"] == user
                && b["permissions"]["can_send_messages"] == false
        });
        let approved = calls
            .iter()
            .position(|(m, b)| m == "approveChatJoinRequest" && b["user_id"] == user);
        assert!(
            matches!((muted, approved), (Some(m), Some(a)) if m < a),
            "{user}: muted, then let in ({muted:?}, {approved:?})"
        );
    }
    // Arriving, they are muted again (once, for the arrival's two events),
    // and keep their place.
    let mutes = |api: &Api| {
        api.sent("restrictChatMember", CHAT)
            .into_iter()
            .filter(|b| b["user_id"] == 302)
            .count()
    };
    let before = mutes(&api);
    dispatch(&e, &let_in(40, 302, BOT, late + 1), late + 1).await?;
    let who = json!({"id":302,"first_name":"R302"});
    let joined_message: Update = serde_json::from_value(json!({"update_id":41,"message":{
        "message_id":41,"date":late + 1,
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":who.clone(),
        "new_chat_members":[who]}}))?;
    dispatch(&e, &joined_message, late + 1).await?;
    assert_eq!(mutes(&api), before + 1);
    assert!(
        rows(&e)
            .await?
            .contains(&(302, "waiting".into(), "converted".into()))
    );
    Ok(())
}

#[tokio::test]
async fn no_automatic_pass_and_no_welcome_while_the_queue_is_on() -> Result<()> {
    let (e, api) = setup(
        json!({"slots_private":5,"slots_group":5,"trigger_count":2,"trigger_seconds":60}),
        json!({"auto_pass":true,"auto_premium":true}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "welcome",
        &json!({"enabled":true,"content":{"text":"欢迎 {user}"}}),
    )
    .await?;
    dispatch(&e, &joined(1, 100, false), AT).await?;
    dispatch(&e, &joined(2, 101, false), AT).await?;
    // A Premium member would pass at once; while the queue is on they queue.
    dispatch(&e, &joined(3, 102, true), AT).await?;
    assert!(
        rows(&e)
            .await?
            .contains(&(102, "waiting".into(), "direct".into()))
    );
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 1).await?;
    let asked = dispatch(&e, &private(10, 102, &format!("/start fq_{CHAT}")), AT + 2).await?;
    let data = asked[0].body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    dispatch(&e, &click(11, 102, &data), AT + 3).await?;
    assert_eq!(challenge(&e, 102).await?.unwrap().1, "released");
    assert!(
        !texts(&api, CHAT).iter().any(|t| t.contains("欢迎")),
        "no welcome each during a flood"
    );
    // An administrator's own additions go the usual way (trusted).
    dispatch(&e, &let_in(12, 150, OWNER, AT + 4), AT + 4).await?;
    assert!(!rows(&e).await?.iter().any(|(u, _, _)| *u == 150));
    Ok(())
}

#[tokio::test]
async fn an_inbox_page_leaves_room_for_other_chats() -> Result<()> {
    let (e, _) = setup(small(), json!({})).await?;
    for n in 0..30 {
        e.db.receive(&e.tenant, &said(n + 1, 500 + n)).await?;
    }
    e.db.receive(&e.tenant, &private(99, 77, "/id")).await?;
    let (page, more) = e.db.pending_page(&e.tenant).await?;
    assert_eq!(page.len(), 11, "ten of the busy group, and the other chat");
    assert!(page.iter().any(|(_, u)| u.update_id == 99));
    assert!(more);
    Ok(())
}

#[tokio::test]
async fn the_group_page_shows_the_queue_and_its_settings() -> Result<()> {
    let (e, _) = setup(small(), json!({})).await?;
    for n in 0..4 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    let page = gouer::bot::pages::render(&e.db, &e.scope(CHAT), "floodgate", None, OWNER, "zh-CN")
        .await?
        .unwrap();
    let text = page.body["text"].as_str().unwrap();
    assert!(
        text.contains("防洪排队中") && text.contains("排队中: 2"),
        "{text}"
    );
    let data = page.body["reply_markup"].to_string();
    for field in [
        "slots_private",
        "slots_group",
        "trigger_count",
        "trigger_seconds",
    ] {
        assert!(
            data.contains(&format!("p:{CHAT}:floodgate:{field}:")),
            "{field}"
        );
    }
    // Readable on a narrow screen (10-01, the user's 「私聊...同时」): every
    // setting's name is a row of its own, in full and with the value now;
    // no row carries more than four buttons.
    let rows: Vec<Vec<(String, String)>> = page.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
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
    assert!(rows.iter().all(|row| row.len() <= 4), "{rows:?}");
    let captions: Vec<&str> = rows
        .iter()
        .filter(|row| row.len() == 1 && row[0].1 == "noop")
        .map(|row| row[0].0.as_str())
        .collect();
    assert_eq!(
        captions,
        [
            "私聊作答：同时验证 2 人 ⬇️",
            "群内作答：同时验证 2 人 ⬇️",
            "触发人数：3 人 ⬇️",
            "触发秒数：60 秒 ⬇️"
        ]
    );
    // Under each, its presets and ✏️: a preset in use is ticked; a typed
    // value that is none of them shows in the ✏️ cell, ticked.
    let under = |caption: &str| -> Vec<String> {
        let at = rows.iter().position(|row| row[0].0 == caption).unwrap();
        rows[at + 1].iter().map(|(text, _)| text.clone()).collect()
    };
    assert_eq!(
        under("私聊作答：同时验证 2 人 ⬇️"),
        ["20", "50", "100", "✅ ✏️ 2"]
    );
    assert_eq!(under("触发人数：3 人 ⬇️"), ["10", "30", "100", "✅ ✏️ 3"]);
    let seconds = under("触发秒数：60 秒 ⬇️");
    assert_eq!(seconds[..3], ["30", "✅ 60", "300"]);
    assert!(seconds[3].contains("自定义"), "{seconds:?}");
    assert_eq!(queue::counts(&e.db, &e.scope(CHAT)).await?, (2, 0));
    Ok(())
}

/// The service message a member's joining also brings.
fn service_join(id: i64, user: i64) -> Update {
    let who = json!({"id":user,"first_name":format!("N{user}")});
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":who.clone(),
        "new_chat_members":[who]}}))
    .unwrap()
}

#[tokio::test]
async fn a_member_joining_counts_once_though_two_events_come() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for (n, user) in [100, 101].into_iter().enumerate() {
        let id = 10 * (n as i64 + 1);
        dispatch(&e, &joined(id, user, false), AT).await?;
        dispatch(&e, &service_join(id + 1, user), AT).await?;
    }
    // Two members, four events: under the threshold of three.
    assert!(rows(&e).await?.is_empty());
    assert_eq!(gates(&api), 2);
    // The third member starts the queue; the service message after it adds
    // nothing, and the two before stay with their own challenges.
    dispatch(&e, &joined(30, 102, false), AT).await?;
    dispatch(&e, &service_join(31, 102), AT).await?;
    assert_eq!(
        rows(&e).await?,
        vec![(102, "waiting".into(), "direct".into())]
    );
    Ok(())
}

#[tokio::test]
async fn answering_in_the_group_each_question_names_its_member() -> Result<()> {
    let (e, api) = setup(small(), json!({"place":"group"})).await?;
    for n in 0..5 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 1).await?;
    let sent = api.sent("sendMessage", CHAT);
    // The two started are asked in the group, each named; no private link.
    for user in [102, 103] {
        let question = sent
            .iter()
            .find(|b| b.to_string().contains(&format!("v:{CHAT}:{user}:")))
            .unwrap_or_else(|| panic!("{user} asked in the group"));
        assert!(
            question["text"]
                .as_str()
                .unwrap()
                .starts_with(&format!("<a href=\"tg://user?id={user}\">")),
            "{question}"
        );
        assert_eq!(question["parse_mode"], "HTML");
        // Their time from the question's arrival.
        assert_eq!(challenge(&e, user).await?.unwrap().2, AT + 1 + 120);
    }
    // The one waiting learns how the queue goes, with no button.
    let notice = sent
        .iter()
        .find(|b| b["text"].as_str().unwrap_or("").contains("1 人排"))
        .expect("the queue's notice");
    assert!(notice.get("reply_markup").is_none(), "{notice}");
    Ok(())
}

#[tokio::test]
async fn requests_waiting_bring_no_notice_to_the_group() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    for n in 0..6 {
        dispatch(&e, &request(n + 1, 200 + n), AT).await?;
    }
    worker::round_once(&e, CHAT, AT).await?;
    pump(&e, AT + 1).await?;
    // Four queued, two asked in private, two told their place: the group,
    // which they cannot read yet, hears nothing.
    assert!(api.sent("sendMessage", CHAT).is_empty());
    Ok(())
}

/// 10-03 `/入群`: someone waiting in the queue, let in by hand, leaves it (no
/// turn of theirs comes); the member's mute goes, the request is approved,
/// and arriving they are neither muted nor queued again.
#[tokio::test]
async fn the_join_command_takes_someone_out_of_the_queue() -> Result<()> {
    let (e, api) = setup(small(), json!({})).await?;
    let command = |id: i64, text: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
            "from":{"id":OWNER,"first_name":"O"},"text":text}}))
        .unwrap()
    };
    for n in 0..4 {
        dispatch(&e, &joined(n + 1, 100 + n, false), AT).await?;
    }
    dispatch(&e, &request(5, 200), AT).await?;
    assert_eq!(
        rows(&e).await?,
        vec![
            (102, "waiting".into(), "direct".into()),
            (103, "waiting".into(), "direct".into()),
            (200, "waiting".into(), "request".into()),
        ]
    );
    // A member waiting muted: out of the queue, the group's permissions back.
    api.member(
        103,
        json!({"status":"restricted","is_member":true,"can_send_messages":false,"user":{"id":103}}),
    );
    let done = dispatch(&e, &command(10, "/入群 103"), AT + 1).await?;
    assert!(
        done.iter().any(|x| x.body["text"]
            .as_str()
            .is_some_and(|t| t.contains("已解除禁言與限制"))),
        "{done:?}"
    );
    assert!(
        api.sent("restrictChatMember", CHAT)
            .iter()
            .any(|b| b["user_id"] == 103 && b["permissions"]["can_send_messages"] == true)
    );
    // A request waiting: approved, and its arrival is not muted.
    api.member(200, json!({"status":"left","user":{"id":200}}));
    dispatch(&e, &command(11, "/入群 200"), AT + 2).await?;
    let approvals = |user: i64| {
        api.sent("approveChatJoinRequest", CHAT)
            .iter()
            .filter(|b| b["user_id"] == user)
            .count()
    };
    assert_eq!(approvals(200), 1);
    dispatch(&e, &let_in(12, 200, BOT, AT + 3), AT + 3).await?;
    assert!(
        !api.sent("restrictChatMember", CHAT)
            .iter()
            .any(|b| b["user_id"] == 200)
    );
    assert_eq!(
        rows(&e).await?,
        vec![
            (102, "waiting".into(), "direct".into()),
            (103, "done".into(), "direct".into()),
            (200, "done".into(), "request".into()),
        ]
    );
    // The queue goes on without them: no turn, no question, and what the
    // member says stays.
    worker::round_once(&e, CHAT, AT + 4).await?;
    pump(&e, AT + 4).await?;
    assert_eq!(challenge(&e, 102).await?.unwrap().1, "pending");
    assert!(challenge(&e, 103).await?.is_none());
    assert!(challenge(&e, 200).await?.is_none());
    let effects = dispatch(&e, &said(50, 103), AT + 5).await?;
    assert!(!effects.iter().any(|x| x.method == "deleteMessage"));
    Ok(())
}

#[test]
fn each_members_administrator_actions_have_a_lane_of_their_own() {
    let job = |method: &str, body: Value| gouer::db::Job {
        id: "j".into(),
        tenant: "t".into(),
        chat: CHAT,
        kind: "telegram".into(),
        body: json!({"method":method,"body":body}),
        attempts: 1,
    };
    let mute = |user: i64| {
        job(
            "restrictChatMember",
            json!({"chat_id":CHAT,"user_id":user,"permissions":{"can_send_messages":false}}),
        )
    };
    assert_eq!(gouer::runtime::member_lane(&mute(101)), 101);
    assert_eq!(gouer::runtime::member_lane(&mute(102)), 102);
    assert_eq!(
        gouer::runtime::member_lane(&job(
            "approveChatJoinRequest",
            json!({"chat_id":CHAT,"user_id":103})
        )),
        103
    );
    // Messages and deletions keep the group's lane.
    assert_eq!(
        gouer::runtime::member_lane(&job("sendMessage", json!({"chat_id":CHAT,"text":"x"}))),
        0
    );
    assert_eq!(
        gouer::runtime::member_lane(&job(
            "deleteMessage",
            json!({"chat_id":CHAT,"message_id":5})
        )),
        0
    );
}
