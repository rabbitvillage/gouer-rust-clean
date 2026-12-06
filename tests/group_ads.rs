//! 群內廣告 (09-28, settled by the owner and the user by phone): the owners
//! set an ad of its own on /ads (text and up to six link buttons) and tick the
//! groups it goes to. Each ticked group gets one message, pinned without a
//! notification, edited in place when the ad changes, and put back when it is
//! deleted or unpinned, at most six times a group a day. Groups where the bot
//! may not pin still get it, and /ads marks them. A group's owner has no
//! switch for it; unticking a group or switching the ad off takes it out.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        ads::{self, Ads, GroupAd, Sponsor},
        api::{ApiError, BotApi},
        editor::error_text,
        engine::Engine,
        settings,
    },
    content::groupad,
    db::Database,
    model::{Effect, Scope, Update},
    payments::clones,
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicI64, Ordering},
    },
};

/// 2027-01-15 16:00 in Taipei (the default time zone): the day's checks
/// below all fall on the same day.
const AT: i64 = 1_800_000_000;
/// The bot's owner (GOUER_OWNER_USERS in this test binary).
const OWNER: i64 = 2;
/// Someone else.
const OTHER: i64 = 3;
/// Each group's creator: not the bot's owner.
const CREATOR: i64 = 5;
const BOT: i64 = 99;
const A: i64 = -1_001_000_000_001;
const B: i64 = -1_001_000_000_002;
const C: i64 = -1_001_000_000_003;
const D: i64 = -1_001_000_000_004;

fn owners_configured() {
    static SET: Once = Once::new();
    // SAFETY: set once, before this binary's tests read it; every test in
    // this binary uses the same value.
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

/// A group as the platform holds it: the bot's member record, the messages
/// in it (id → text) and its pinned messages, newest last.
struct Group {
    title: &'static str,
    bot: Value,
    /// The platform refuses the bot's posts there with this code (403: out
    /// or muted; 400: something in the ad) whatever the record says.
    refuses: Option<i64>,
    /// The platform refuses the bot's pins there (400) whatever the record says.
    refuses_pins: bool,
    /// The platform refuses edits there (400) though the message is there
    /// (a button's link it will not take, say).
    refuses_edits: bool,
    /// The next send or edit there reaches the group, but its answer is
    /// lost on the way back (this error instead).
    lost_answer: Option<ApiError>,
    /// Asking the bot's member record there fails with this code.
    member_refused: Option<i64>,
    messages: BTreeMap<i64, String>,
    /// What each message shows (text, formatting, buttons): an edit that
    /// changes none of it is refused (message is not modified).
    looks: BTreeMap<i64, Value>,
    pinned: Vec<i64>,
}
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
    groups: Mutex<BTreeMap<i64, Group>>,
}
fn admin(pin: bool, delete: bool) -> Value {
    json!({"status":"administrator","user":{"id":BOT},"can_delete_messages":delete,
        "can_restrict_members":true,"can_invite_users":true,"can_pin_messages":pin})
}
fn member() -> Value {
    json!({"status":"member","user":{"id":BOT}})
}
fn muted() -> Value {
    json!({"status":"restricted","user":{"id":BOT},"is_member":true,"can_send_messages":false})
}
impl Default for Api {
    fn default() -> Self {
        let group = |title| Group {
            title,
            bot: admin(true, true),
            refuses: None,
            refuses_pins: false,
            refuses_edits: false,
            lost_answer: None,
            member_refused: None,
            messages: BTreeMap::new(),
            looks: BTreeMap::new(),
            pinned: vec![],
        };
        Self {
            calls: Mutex::default(),
            sequence: AtomicI64::new(500),
            groups: Mutex::new(BTreeMap::from([
                (A, group("甲群")),
                (B, group("乙群")),
                (C, group("丙群")),
                (D, group("丁群")),
            ])),
        }
    }
}
impl Api {
    fn sent(&self, method: &str, chat: i64) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == method && b["chat_id"] == chat)
            .map(|(_, b)| b.clone())
            .collect()
    }
    fn set_bot(&self, chat: i64, record: Value) {
        self.groups.lock().unwrap().get_mut(&chat).unwrap().bot = record;
    }
    fn refuse(&self, chat: i64, posts: bool, pins: bool) {
        let mut groups = self.groups.lock().unwrap();
        let group = groups.get_mut(&chat).unwrap();
        group.refuses = posts.then_some(403);
        group.refuses_pins = pins;
    }
    fn with_group(&self, chat: i64, change: impl FnOnce(&mut Group)) {
        change(self.groups.lock().unwrap().get_mut(&chat).unwrap());
    }
    /// What the group's members see pinned on top.
    fn pinned(&self, chat: i64) -> Option<i64> {
        self.groups.lock().unwrap()[&chat].pinned.last().copied()
    }
    fn pins(&self, chat: i64) -> Vec<i64> {
        self.groups.lock().unwrap()[&chat].pinned.clone()
    }
    /// The bot's messages still in the group.
    fn messages(&self, chat: i64) -> BTreeMap<i64, String> {
        self.groups.lock().unwrap()[&chat].messages.clone()
    }
    /// An admin unpins everything.
    fn unpin_all(&self, chat: i64) {
        self.groups
            .lock()
            .unwrap()
            .get_mut(&chat)
            .unwrap()
            .pinned
            .clear();
    }
    /// An admin deletes a message (a deleted pin is unpinned with it).
    fn delete(&self, chat: i64, id: i64) {
        let mut groups = self.groups.lock().unwrap();
        let group = groups.get_mut(&chat).unwrap();
        group.messages.remove(&id);
        group.pinned.retain(|p| *p != id);
    }
    /// An admin pins a message of their own.
    fn pin_other(&self, chat: i64, id: i64) {
        self.groups
            .lock()
            .unwrap()
            .get_mut(&chat)
            .unwrap()
            .pinned
            .push(id);
    }
}
fn refused() -> ApiError {
    ApiError::Rejected {
        code: 400,
        retry_after: None,
    }
}
/// What a message shows, as an edit compares it.
fn look(body: &Value) -> Value {
    json!({"text":body["text"],
        "entities":body.get("entities").cloned().unwrap_or_else(|| json!([])),
        "buttons":body["reply_markup"]["inline_keyboard"].as_array().cloned().unwrap_or_default()})
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        let mut groups = self.groups.lock().unwrap();
        if chat >= 0 {
            return Ok(match method {
                "sendMessage" => json!({"message_id":self.sequence.fetch_add(1, Ordering::SeqCst),
                    "date":AT,"chat":{"id":chat}}),
                _ => json!(true),
            });
        }
        let Some(group) = groups.get_mut(&chat) else {
            return Err(refused());
        };
        let answer = self.answer(group, chat, method, &body);
        // The platform acted, but its answer never came back.
        if answer.is_ok()
            && matches!(method, "sendMessage" | "editMessageText")
            && let Some(error) = group.lost_answer.take()
        {
            return Err(error);
        }
        answer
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
impl Api {
    fn answer(
        &self,
        group: &mut Group,
        chat: i64,
        method: &str,
        body: &Value,
    ) -> Result<Value, ApiError> {
        let rights = groupad::Rights::of(&group.bot);
        let id = body["message_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" if group.member_refused.is_some() => {
                return Err(ApiError::Rejected {
                    code: group.member_refused.unwrap(),
                    retry_after: Some(5),
                });
            }
            "getChatMember" => match body["user_id"].as_i64() {
                Some(BOT) => group.bot.clone(),
                Some(CREATOR) => json!({"status":"creator","user":{"id":CREATOR}}),
                user => json!({"status":"member","user":{"id":user}}),
            },
            "getChat" => {
                let mut info = json!({"id":chat,"type":"supergroup","title":group.title});
                if let Some(pinned) = group.pinned.last() {
                    info["pinned_message"] = json!({"message_id":pinned,"chat":{"id":chat}});
                }
                info
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":CREATOR}}]),
            "getChatMemberCount" => json!(10),
            "sendMessage" => {
                if let Some(code) = group.refuses.or((!rights.send).then_some(403)) {
                    return Err(ApiError::Rejected {
                        code,
                        retry_after: None,
                    });
                }
                let id = self.sequence.fetch_add(1, Ordering::SeqCst);
                group
                    .messages
                    .insert(id, body["text"].as_str().unwrap_or("").into());
                group.looks.insert(id, look(body));
                json!({"message_id":id,"date":AT,"chat":{"id":chat}})
            }
            "editMessageText" => {
                if group.refuses_edits
                    || !group.messages.contains_key(&id)
                    || group.looks.get(&id) == Some(&look(body))
                {
                    return Err(refused());
                }
                group
                    .messages
                    .insert(id, body["text"].as_str().unwrap_or("").into());
                group.looks.insert(id, look(body));
                json!({"message_id":id,"chat":{"id":chat}})
            }
            // A message pinned already is refused (CHAT_NOT_MODIFIED): the
            // platform may not move it to the top, so the bot must not count
            // on it.
            "pinChatMessage" => {
                if !rights.pin
                    || group.refuses_pins
                    || !group.messages.contains_key(&id)
                    || group.pinned.contains(&id)
                {
                    return Err(refused());
                }
                group.pinned.push(id);
                json!(true)
            }
            "unpinChatMessage" => {
                if !rights.pin || !group.pinned.contains(&id) {
                    return Err(refused());
                }
                group.pinned.retain(|p| *p != id);
                json!(true)
            }
            "deleteMessage" | "deleteMessages" => {
                let ids: Vec<i64> = body["message_ids"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_else(|| vec![id]);
                for id in ids {
                    group.messages.remove(&id);
                    group.looks.remove(&id);
                    group.pinned.retain(|p| *p != id);
                }
                json!(true)
            }
            _ => json!(true),
        })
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
    // The bot's owner enables each group: its own creator is nobody to
    // the bot (人群權限分組, 10-10).
    for chat in [A, B, C, D] {
        e.bind(chat, OWNER).await?;
    }
    for user in [OWNER, OTHER, CREATOR] {
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    api.calls.lock().unwrap().clear();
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
fn buttons(effects: &[Effect]) -> Vec<(String, String)> {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter())
        .map(|b| {
            (
                b["text"].as_str().unwrap().to_owned(),
                b["callback_data"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect()
}
fn labels(effects: &[Effect]) -> Vec<String> {
    buttons(effects)
        .into_iter()
        .map(|(label, _)| label)
        .collect()
}
fn press(effects: &[Effect], label: &str) -> String {
    buttons(effects)
        .into_iter()
        .find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("no button {label}: {:?}", labels(effects)))
        .1
}
/// The button whose label starts with `start` (a group's, with its marks).
fn press_group(effects: &[Effect], start: &str) -> String {
    buttons(effects)
        .into_iter()
        .find(|(text, _)| text.starts_with(start))
        .unwrap_or_else(|| panic!("no button {start}: {:?}", labels(effects)))
        .1
}
/// A private hint the click left (the answer's text, relayed).
fn hint(effects: &[Effect]) -> String {
    effects
        .iter()
        .find(|x| x.method == "sendMessage" && x.body["_after_send"]["hint"] == true)
        .and_then(|x| x.body["text"].as_str())
        .unwrap_or_else(|| panic!("no hint: {effects:?}"))
        .to_owned()
}
fn refusal(error: anyhow::Error) -> String {
    error_text(&error, "zh-TW").unwrap_or_else(|| format!("uncurated: {error}"))
}
/// Every callback on a page fits the platform's 64 bytes.
fn short_callbacks(effects: &[Effect]) {
    for (_, data) in buttons(effects) {
        assert!(data.len() <= 64, "{data}");
    }
}
/// Run every job due by `at`, as the job runner does.
async fn pump(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
/// The scheduler's round at `at`, then its jobs.
async fn tick(e: &Engine, at: i64) -> Result<()> {
    schedule_once(e, at).await?;
    pump(e, at).await
}
/// A group's row in group_ads: message, pinned (1 on top, 2 its last pin
/// refused), problem, restores.
async fn row(e: &Engine, chat: i64) -> Result<(i64, i64, String, i64)> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT message_id,pinned,problem,restores FROM group_ads WHERE tenant=? AND chat_id=?",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .fetch_one(&e.db.pool)
    .await?)
}
/// The owner writes the ad (text, then buttons), ticks `chats` and switches
/// it on; the jobs have not run yet. Returns the /ads page after that.
async fn place(e: &Engine, chats: &[&str], at: i64) -> Result<Vec<Effect>> {
    let page = e.handle(&text(1, OWNER, "/ads"), at).await?;
    e.handle(&click(2, OWNER, &press(&page, "✏️ 廣告內容")), at)
        .await?;
    let page = e
        .handle(&text(3, OWNER, "本群廣告位招商，聯繫客服"), at)
        .await?;
    e.handle(&click(4, OWNER, &press(&page, "🔗 廣告按鈕")), at)
        .await?;
    let page = e
        .handle(
            &text(
                5,
                OWNER,
                "官網 | https://example.com/?a=1&b=2\n聯繫客服 https://t.me/helper",
            ),
            at,
        )
        .await?;
    let mut list = e
        .handle(&click(6, OWNER, &press(&page, "🏘 投放群組")), at)
        .await?;
    for (n, title) in chats.iter().enumerate() {
        list = e
            .handle(
                &click(
                    10 + n as i64,
                    OWNER,
                    &press_group(&list, &format!("❌ {title}")),
                ),
                at,
            )
            .await?;
    }
    let page = e
        .handle(&click(20, OWNER, &press(&list, "« 返回")), at)
        .await?;
    let page = e
        .handle(&click(21, OWNER, &press(&page, "✅ 開啟群內廣告")), at)
        .await?;
    Ok(page)
}
/// The group's current ad message.
async fn ad_in(e: &Engine, chat: i64) -> Result<i64> {
    Ok(row(e, chat).await?.0)
}

#[tokio::test]
async fn the_owner_places_a_pinned_ad_in_the_chosen_groups_only() -> Result<()> {
    let (e, api) = setup().await?;
    let page = e.handle(&text(1, OWNER, "/ads"), AT).await?;
    let body = shown(&page);
    assert!(
        body.contains("📌 <b>群內廣告</b>: ❌ 關閉\n在勾選的群裡發一則廣告並置頂（不通知成員）"),
        "{body}"
    );
    assert!(body.contains("內容: （尚未設定）\n廣告按鈕: 0/6\n投放群組: 0 個"));
    short_callbacks(&page);
    // The text keeps its formatting; a custom emoji stays its plain emoji.
    let prompt = e
        .handle(&click(2, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    assert!(shown(&prompt).contains("目前內容: （尚未設定）"));
    assert!(shown(&prompt).contains("1 至 1000 字"));
    let page = e
        .handle(
            &say(
                3,
                OWNER,
                json!({"text":"🔥本群廣告位招商，聯繫客服","entities":[
                    {"type":"custom_emoji","offset":0,"length":2,"custom_emoji_id":"5368324170671202286"},
                    {"type":"bold","offset":2,"length":7}]}),
            ),
            AT,
        )
        .await?;
    assert!(shown(&page).contains("內容: 🔥本群廣告位招商，聯繫客服"));
    e.handle(&click(4, OWNER, &press(&page, "🔗 廣告按鈕")), AT)
        .await?;
    let page = e
        .handle(
            &text(
                5,
                OWNER,
                "官網 | https://example.com/?a=1&b=2\n聯繫客服 https://t.me/helper",
            ),
            AT,
        )
        .await?;
    assert!(shown(&page).contains("廣告按鈕: 2/6"));
    // Written but off: nothing goes anywhere.
    pump(&e, AT).await?;
    for chat in [A, B, C, D] {
        assert!(api.sent("sendMessage", chat).is_empty());
    }
    // Every group of the bot is listed, unticked; tick 甲群 and 丙群.
    let list = e
        .handle(&click(6, OWNER, &press(&page, "🏘 投放群組")), AT)
        .await?;
    assert!(
        shown(&list).contains("已勾選 0 個 · 第 1/1 頁"),
        "{}",
        shown(&list)
    );
    let mut names = labels(&list);
    names.sort();
    assert_eq!(
        names,
        ["« 返回", "❌ 丁群", "❌ 丙群", "❌ 乙群", "❌ 甲群"]
    );
    short_callbacks(&list);
    let list = e
        .handle(&click(7, OWNER, &press(&list, "❌ 甲群")), AT)
        .await?;
    let list = e
        .handle(&click(8, OWNER, &press(&list, "❌ 丙群")), AT)
        .await?;
    let mut names = labels(&list);
    names.sort();
    assert_eq!(
        names,
        ["« 返回", "✅ 丙群", "✅ 甲群", "❌ 丁群", "❌ 乙群"]
    );
    assert!(shown(&list).contains("已勾選 2 個"));
    pump(&e, AT).await?;
    assert!(api.sent("sendMessage", A).is_empty(), "still off");
    let page = e
        .handle(&click(9, OWNER, &press(&list, "« 返回")), AT)
        .await?;
    assert!(shown(&page).contains("投放群組: 2 個"));
    let page = e
        .handle(&click(10, OWNER, &press(&page, "✅ 開啟群內廣告")), AT)
        .await?;
    assert!(shown(&page).contains("📌 <b>群內廣告</b>: ✅ 開啟"));
    assert!(labels(&page).contains(&"⏸ 關閉群內廣告".to_owned()));
    // The scheduler comes round before the jobs run, and the runner takes
    // its checks and the owner's change in one round (as a group's lane
    // does): each looks at the group, and one ad is sent.
    schedule_once(&e, AT).await?;
    let mut round = vec![];
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        round.push(job);
    }
    assert_eq!(
        round.iter().filter(|j| j.kind == "group_ad").count(),
        4,
        "two runs for each of the two groups"
    );
    for job in &round {
        execute_job_at(&e, job, AT).await?;
    }
    pump(&e, AT).await?;
    // One ad in each ticked group, sent and pinned without a notification.
    for chat in [A, C] {
        let sent = api.sent("sendMessage", chat);
        assert_eq!(sent.len(), 1, "{chat}");
        let ad = &sent[0];
        assert_eq!(ad["text"], "🔥本群廣告位招商，聯繫客服");
        assert_eq!(
            ad["entities"],
            json!([{"type":"bold","offset":2,"length":7}])
        );
        assert_eq!(
            ad["reply_markup"]["inline_keyboard"],
            json!([[{"text":"官網","url":"https://example.com/?a=1&b=2"}],
                [{"text":"聯繫客服","url":"https://t.me/helper"}]])
        );
        assert_eq!(ad["link_preview_options"]["is_disabled"], true);
        assert_eq!(ad["disable_notification"], true);
        assert!(
            ad.as_object().unwrap().keys().all(|k| !k.starts_with('_')),
            "{ad}"
        );
        let id = api.messages(chat).into_keys().next().unwrap();
        let pins = api.sent("pinChatMessage", chat);
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0]["message_id"], id);
        assert_eq!(pins[0]["disable_notification"], true);
        assert_eq!(api.pinned(chat), Some(id));
        assert_eq!(row(&e, chat).await?, (id, 1, String::new(), 0));
    }
    for chat in [B, D] {
        assert!(api.sent("sendMessage", chat).is_empty());
        assert!(api.sent("pinChatMessage", chat).is_empty());
    }
    // Run again (a queued run repeats, the owner's change is seen twice, the
    // scheduler comes round): still one ad each.
    groupad::sync(&e, AT).await?;
    tick(&e, AT + 60).await?;
    tick(&e, AT + 1800).await?;
    for chat in [A, C] {
        assert_eq!(api.sent("sendMessage", chat).len(), 1);
        assert_eq!(api.sent("pinChatMessage", chat).len(), 1);
        assert_eq!(api.messages(chat).len(), 1);
    }
    // The half-hour check asked what is pinned there, and only there.
    assert_eq!(api.sent("getChat", A).len(), 1);
    assert_eq!(api.sent("getChat", C).len(), 1);
    assert!(api.sent("getChat", B).is_empty());
    let stored = ads::load(&e.db, &e.tenant).await?;
    assert!(stored.group_ad.ready());
    let mut chats = stored.group_ad_chats.clone();
    chats.sort();
    assert_eq!(chats, [C, A]);
    Ok(())
}

#[tokio::test]
async fn editing_the_ad_updates_it_in_place_and_reposts_when_deleted() -> Result<()> {
    let (e, api) = setup().await?;
    let page = place(&e, &["甲群"], AT).await?;
    pump(&e, AT).await?;
    let first = ad_in(&e, A).await?;
    assert_eq!(api.messages(A)[&first], "本群廣告位招商，聯繫客服");
    // A new text: the same message, edited, buttons kept.
    e.handle(&click(30, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    let page = e
        .handle(
            &say(
                31,
                OWNER,
                json!({"text":"新的廣告","entities":[{"type":"italic","offset":0,"length":2}]}),
            ),
            AT,
        )
        .await?;
    pump(&e, AT).await?;
    let edits = api.sent("editMessageText", A);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["message_id"], first);
    assert_eq!(edits[0]["text"], "新的廣告");
    assert_eq!(
        edits[0]["entities"],
        json!([{"type":"italic","offset":0,"length":2}])
    );
    assert_eq!(
        edits[0]["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(api.messages(A)[&first], "新的廣告");
    assert_eq!(
        api.sent("sendMessage", A).len(),
        1,
        "edited, not sent again"
    );
    // The same text again changes nothing, so nothing is edited (the
    // platform refuses an edit that changes nothing).
    e.handle(&click(32, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    let page = e
        .handle(
            &say(
                33,
                OWNER,
                json!({"text":"新的廣告","entities":[{"type":"italic","offset":0,"length":2}]}),
            ),
            AT,
        )
        .await?;
    pump(&e, AT).await?;
    assert_eq!(api.sent("editMessageText", A).len(), 1);
    // Two quick changes: only the last one is shown.
    e.handle(&click(34, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    let page = e.handle(&text(35, OWNER, "第一次改"), AT).await?;
    e.handle(&click(36, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    let page = e.handle(&text(37, OWNER, "第二次改"), AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.messages(A)[&first], "第二次改");
    // An admin deletes the ad; the next change finds it gone and posts it
    // again, pinned, with the new buttons.
    api.delete(A, first);
    e.handle(&click(38, OWNER, &press(&page, "🔗 廣告按鈕")), AT)
        .await?;
    e.handle(&text(39, OWNER, "只有一個 | https://one.example"), AT)
        .await?;
    pump(&e, AT).await?;
    let sent = api.sent("sendMessage", A);
    assert_eq!(sent.len(), 2);
    let second = ad_in(&e, A).await?;
    assert_ne!(second, first);
    assert_eq!(api.messages(A).into_keys().collect::<Vec<_>>(), [second]);
    assert_eq!(api.messages(A)[&second], "第二次改");
    assert_eq!(
        sent[1]["reply_markup"]["inline_keyboard"],
        json!([[{"text":"只有一個","url":"https://one.example"}]])
    );
    assert_eq!(api.pinned(A), Some(second));
    // Posting a deleted ad again is a restore.
    assert_eq!(row(&e, A).await?, (second, 1, String::new(), 1));
    // No buttons: the edit takes the old ones away.
    let page = e.handle(&text(40, OWNER, "/ads"), AT).await?;
    e.handle(&click(41, OWNER, &press(&page, "🔗 廣告按鈕")), AT)
        .await?;
    e.handle(&text(42, OWNER, "-"), AT).await?;
    pump(&e, AT).await?;
    let edits = api.sent("editMessageText", A);
    let last = edits.last().unwrap();
    assert_eq!(last["message_id"], second);
    assert_eq!(last["reply_markup"]["inline_keyboard"], json!([]));
    assert_eq!(api.messages(A).len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_removed_pin_is_restored_within_the_daily_cap() -> Result<()> {
    let (e, api) = setup().await?;
    place(&e, &["甲群"], AT).await?;
    pump(&e, AT).await?;
    let first = ad_in(&e, A).await?;
    let mut at = AT;
    // 1. An admin unpins it: the next check pins it again, quietly.
    api.unpin_all(A);
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.pinned(A), Some(first));
    let pins = api.sent("pinChatMessage", A);
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[1]["disable_notification"], true);
    assert_eq!(row(&e, A).await?.3, 1);
    // A check that finds it pinned changes nothing.
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.sent("pinChatMessage", A).len(), 2);
    assert_eq!(row(&e, A).await?.3, 1);
    // 2. An admin pins a message of their own after it: the ad goes back on
    // top, and their pin stays.
    api.pin_other(A, 7777);
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.pins(A), [7777, first]);
    assert_eq!(row(&e, A).await?.3, 2);
    // 3. An admin deletes it: the pin is refused, so it is posted again and
    // pinned (one restore, not two).
    api.delete(A, first);
    at += 1800;
    tick(&e, at).await?;
    let second = ad_in(&e, A).await?;
    assert_ne!(second, first);
    assert_eq!(api.pinned(A), Some(second));
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    assert_eq!(row(&e, A).await?, (second, 1, String::new(), 3));
    // 4 to 6: three more unpins, each put back.
    for restores in 4..=6 {
        api.unpin_all(A);
        at += 1800;
        tick(&e, at).await?;
        assert_eq!(api.pinned(A), Some(second), "{restores}");
        assert_eq!(row(&e, A).await?.3, restores);
    }
    let pinned_so_far = api.sent("pinChatMessage", A).len();
    // 7. The day's six are used up: left unpinned, and /ads says so.
    api.unpin_all(A);
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.pinned(A), None);
    assert_eq!(api.sent("pinChatMessage", A).len(), pinned_so_far);
    assert_eq!(row(&e, A).await?, (second, 0, "capped".into(), 6));
    let page = e.handle(&text(50, OWNER, "/ads"), at).await?;
    assert!(
        shown(&page).contains("⚠️ 甲群：今天已補回 6 次，明天再補"),
        "{}",
        shown(&page)
    );
    let list = e
        .handle(&click(51, OWNER, &press(&page, "🏘 投放群組")), at)
        .await?;
    assert!(labels(&list).contains(&"✅ 甲群 ⚠️今日補滿".to_owned()));
    // Later the same day: still nothing.
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.pinned(A), None);
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    // The next day it is put back, and the count starts again.
    at += 86_400;
    tick(&e, at).await?;
    assert_eq!(api.pinned(A), Some(second));
    assert_eq!(row(&e, A).await?, (second, 1, String::new(), 1));
    let page = e.handle(&text(52, OWNER, "/ads"), at).await?;
    assert!(!shown(&page).contains("⚠️"), "{}", shown(&page));
    // A deleted ad on a day already used up waits for the next day too.
    for _ in 0..5 {
        api.unpin_all(A);
        at += 1800;
        tick(&e, at).await?;
    }
    assert_eq!(row(&e, A).await?.3, 6);
    api.delete(A, second);
    at += 1800;
    tick(&e, at).await?;
    assert!(api.messages(A).is_empty());
    assert_eq!(row(&e, A).await?.2, "capped");
    at += 86_400;
    tick(&e, at).await?;
    let third = ad_in(&e, A).await?;
    assert!(third > second);
    assert_eq!(api.pinned(A), Some(third));
    assert_eq!(api.sent("sendMessage", A).len(), 3);
    Ok(())
}

#[tokio::test]
async fn groups_without_pin_rights_still_get_the_ad_and_are_flagged() -> Result<()> {
    let (e, api) = setup().await?;
    // 乙群: an admin without the pin right; 丙群: the bot is muted; 丁群:
    // the platform refuses its posts.
    api.set_bot(B, admin(false, true));
    api.set_bot(C, muted());
    api.set_bot(D, member());
    api.refuse(D, true, false);
    place(&e, &["甲群", "乙群", "丙群", "丁群"], AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.sent("sendMessage", A).len(), 1);
    assert_eq!(api.sent("pinChatMessage", A).len(), 1);
    // No pin right: sent all the same, not pinned.
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    assert!(api.sent("pinChatMessage", B).is_empty());
    assert_eq!(row(&e, B).await?.2, "no_pin");
    // Muted: nothing tried.
    assert!(api.sent("sendMessage", C).is_empty());
    assert_eq!(row(&e, C).await?, (0, 0, "cannot_send".into(), 0));
    // Refused by the platform.
    assert_eq!(api.sent("sendMessage", D).len(), 1);
    assert_eq!(row(&e, D).await?, (0, 0, "cannot_send".into(), 0));
    // /ads names each one; the list marks them.
    let page = e.handle(&text(40, OWNER, "/ads"), AT).await?;
    let body = shown(&page);
    assert!(
        body.contains("⚠️ 乙群：缺置頂權限（照樣發，不置頂；被刪不會補回）"),
        "{body}"
    );
    assert!(body.contains("⚠️ 丙群：無法發送（機器人被踢出、被禁言或不能發言）"));
    assert!(body.contains("⚠️ 丁群：無法發送"));
    assert!(!body.contains("⚠️ 甲群"));
    let list = e
        .handle(&click(41, OWNER, &press(&page, "🏘 投放群組")), AT)
        .await?;
    let mut names = labels(&list);
    names.sort();
    assert_eq!(
        names,
        [
            "« 返回",
            "✅ 丁群 ⚠️缺置頂",
            "✅ 丙群 ⚠️無法發送",
            "✅ 乙群 ⚠️缺置頂",
            "✅ 甲群"
        ]
    );
    // The half-hour check asks nothing it cannot act on: no pin to look at
    // in 乙群, nothing posted in 丙群.
    tick(&e, AT + 1800).await?;
    assert!(api.sent("getChat", B).is_empty());
    assert!(api.sent("sendMessage", C).is_empty());
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    // Rights given: the next checks pin the ad in 乙群 and post it in 丙群.
    api.set_bot(B, admin(true, true));
    api.set_bot(C, admin(true, true));
    tick(&e, AT + 3600).await?;
    let ad = ad_in(&e, B).await?;
    assert_eq!(api.pinned(B), Some(ad));
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    assert_eq!(row(&e, B).await?.2, "");
    let ad = ad_in(&e, C).await?;
    assert!(ad > 0);
    assert_eq!(api.pinned(C), Some(ad));
    // 丁群 is tried again at each check, and marked while refused.
    assert_eq!(api.sent("sendMessage", D).len(), 3);
    let page = e.handle(&text(42, OWNER, "/ads"), AT + 3600).await?;
    let body = shown(&page);
    assert!(!body.contains("乙群："), "{body}");
    assert!(!body.contains("丙群："), "{body}");
    assert!(body.contains("⚠️ 丁群：無法發送"));
    // 丁群 posts again but refuses the pin its record allows: the ad stays
    // unpinned and marked, and the checks after only try the pin again
    // (never a second copy).
    api.set_bot(D, admin(true, true));
    api.refuse(D, false, true);
    tick(&e, AT + 5400).await?;
    let ad = ad_in(&e, D).await?;
    assert!(ad > 0);
    assert_eq!(api.messages(D).len(), 1);
    assert_eq!(api.sent("pinChatMessage", D).len(), 1);
    assert_eq!(row(&e, D).await?.2, "pin_refused");
    for n in 1..=3 {
        tick(&e, AT + 5400 + n * 1800).await?;
    }
    assert_eq!(
        api.messages(D).len(),
        1,
        "one ad, however often the pin fails"
    );
    assert_eq!(api.sent("pinChatMessage", D).len(), 4);
    assert_eq!(row(&e, D).await?, (ad, 2, "pin_refused".into(), 3));
    // Once the platform takes the pin, the mark goes.
    api.refuse(D, false, false);
    tick(&e, AT + 5400 + 4 * 1800).await?;
    assert_eq!(api.pinned(D), Some(ad));
    assert_eq!(row(&e, D).await?, (ad, 1, String::new(), 4));
    Ok(())
}

#[tokio::test]
async fn a_refused_pin_never_leaves_a_second_copy_across_days() -> Result<()> {
    let (e, api) = setup().await?;
    // 甲群: the bot's record lets it pin, but the platform refuses its pins.
    api.refuse(A, false, true);
    place(&e, &["甲群"], AT).await?;
    pump(&e, AT).await?;
    let ad = ad_in(&e, A).await?;
    assert!(ad > 0);
    assert_eq!(api.pinned(A), None);
    assert_eq!(row(&e, A).await?.2, "pin_refused");
    // The day's checks try the pin again six times, then leave it for the
    // day (/ads says so); the next day's checks try again. Only the pin.
    let mut at = AT;
    for _ in 0..8 {
        at += 1800;
        tick(&e, at).await?;
    }
    assert_eq!(row(&e, A).await?, (ad, 2, "capped".into(), 6));
    at = AT + 86_400;
    tick(&e, at).await?;
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(
        api.messages(A).into_keys().collect::<Vec<_>>(),
        [ad],
        "one ad, however long the pin is refused"
    );
    assert_eq!(api.sent("sendMessage", A).len(), 1);
    assert_eq!(row(&e, A).await?, (ad, 2, "pin_refused".into(), 2));
    // /ads says the platform refused the pin (the bot may pin there, so the
    // list has nothing to say about its rights).
    let page = e.handle(&text(50, OWNER, "/ads"), at).await?;
    assert!(
        shown(&page).contains("⚠️ 甲群：置頂被平台拒絕（照樣發，之後再試置頂；被刪不會補回）"),
        "{}",
        shown(&page)
    );
    let list = e
        .handle(&click(51, OWNER, &press(&page, "🏘 投放群組")), at)
        .await?;
    assert!(labels(&list).contains(&"✅ 甲群 ⚠️置頂被拒".to_owned()));
    // Once the platform takes the pin, the mark goes.
    api.refuse(A, false, false);
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.pinned(A), Some(ad));
    assert_eq!(row(&e, A).await?, (ad, 1, String::new(), 3));
    Ok(())
}

#[tokio::test]
async fn an_unknown_outcome_holds_the_group_until_the_owner_looks() -> Result<()> {
    let (e, api) = setup().await?;
    // 甲群: the ad reaches the group, but the answer is lost on the way back
    // (a network failure); 乙群: the platform posts it, then answers with a
    // server error.
    api.with_group(A, |g| g.lost_answer = Some(ApiError::Transport));
    api.with_group(B, |g| {
        g.lost_answer = Some(ApiError::Rejected {
            code: 502,
            retry_after: None,
        })
    });
    let page = place(&e, &["甲群", "乙群", "丙群"], AT).await?;
    pump(&e, AT).await?;
    let copies = |chat| api.messages(chat).into_keys().collect::<Vec<_>>();
    assert_eq!(copies(A).len(), 1);
    assert_eq!(copies(B).len(), 1);
    assert_eq!(ad_in(&e, A).await?, 0, "unknown to the bot");
    assert_eq!(ad_in(&e, B).await?, 0, "unknown to the bot");
    // 丙群: an edit reaches the group, but its answer is lost.
    let c = ad_in(&e, C).await?;
    api.with_group(C, |g| g.lost_answer = Some(ApiError::Transport));
    e.handle(&click(30, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    e.handle(&text(31, OWNER, "新的廣告"), AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.messages(C)[&c], "新的廣告");
    // The checks post nothing more and edit nothing again there: the bot
    // cannot tell what reached those groups.
    let mut at = AT;
    for _ in 0..3 {
        at += 1800;
        tick(&e, at).await?;
    }
    for chat in [A, B, C] {
        assert_eq!(api.sent("sendMessage", chat).len(), 1, "{chat}");
    }
    assert_eq!(copies(C), [c]);
    assert_eq!(api.pinned(C), Some(c));
    assert_eq!(api.sent("editMessageText", C).len(), 1);
    // /ads names the three, and the group list marks them.
    let page = e.handle(&text(40, OWNER, "/ads"), at).await?;
    let body = shown(&page);
    for title in ["甲群", "乙群", "丙群"] {
        assert!(
            body.contains(&format!(
                "⚠️ {title}：結果不明，已暫停：請到群裡確認廣告（多的請刪掉），再到「投放群組」取消勾選、重新勾選"
            )),
            "{body}"
        );
    }
    let list = e
        .handle(&click(41, OWNER, &press(&page, "🏘 投放群組")), at)
        .await?;
    assert!(labels(&list).contains(&"✅ 甲群 ⚠️結果不明".to_owned()));
    // The owner deletes the copy in 甲群 by hand, unticks the group and
    // ticks it again: a fresh ad the bot knows, pinned, and the mark goes.
    api.delete(A, copies(A)[0]);
    let list = e
        .handle(&click(42, OWNER, &press(&list, "✅ 甲群 ⚠️結果不明")), at)
        .await?;
    pump(&e, at).await?;
    e.handle(&click(43, OWNER, &press_group(&list, "❌ 甲群")), at)
        .await?;
    pump(&e, at).await?;
    let fresh = ad_in(&e, A).await?;
    assert!(fresh > 0);
    assert_eq!(copies(A), [fresh]);
    assert_eq!(api.messages(A)[&fresh], "新的廣告");
    assert_eq!(api.pinned(A), Some(fresh));
    at += 1800;
    tick(&e, at).await?;
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    let page = e.handle(&text(44, OWNER, "/ads"), at).await?;
    assert!(!shown(&page).contains("甲群："), "{}", shown(&page));
    assert!(shown(&page).contains("⚠️ 乙群：結果不明"));
    Ok(())
}

#[tokio::test]
async fn a_refused_edit_never_leaves_the_old_ad_behind() -> Result<()> {
    let (e, api) = setup().await?;
    // 乙群: the bot may pin there, but not delete.
    api.set_bot(B, admin(true, false));
    let page = place(&e, &["甲群", "乙群"], AT).await?;
    pump(&e, AT).await?;
    let (a, b) = (ad_in(&e, A).await?, ad_in(&e, B).await?);
    // Two days on, the platform refuses the edits in both groups though the
    // ads are still there (a link it will not take, say).
    let later = AT + 49 * 3600;
    for chat in [A, B] {
        api.with_group(chat, |g| g.refuses_edits = true);
    }
    e.handle(&click(30, OWNER, &press(&page, "✏️ 廣告內容")), later)
        .await?;
    e.handle(&text(31, OWNER, "新的廣告"), later).await?;
    pump(&e, later).await?;
    // 甲群: the bot may delete the old ad, so it is taken out (unpinned and
    // deleted) and the ad posted again: still one, pinned (a restore).
    let fresh = ad_in(&e, A).await?;
    assert_ne!(fresh, a);
    assert_eq!(api.messages(A).into_keys().collect::<Vec<_>>(), [fresh]);
    assert_eq!(api.messages(A)[&fresh], "新的廣告");
    assert_eq!(api.pins(A), [fresh]);
    assert_eq!(row(&e, A).await?, (fresh, 1, String::new(), 1));
    // 乙群: it may not delete a message that old, so nothing is posted: the
    // old ad stays, pinned, and the group waits for the owner.
    assert_eq!(api.messages(B).into_keys().collect::<Vec<_>>(), [b]);
    assert_eq!(api.pins(B), [b]);
    tick(&e, later + 1800).await?;
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    assert_eq!(api.sent("editMessageText", B).len(), 1, "not tried again");
    let page = e.handle(&text(40, OWNER, "/ads"), later + 1800).await?;
    assert!(
        shown(&page).contains("⚠️ 乙群：結果不明"),
        "{}",
        shown(&page)
    );
    assert!(!shown(&page).contains("甲群："));
    Ok(())
}

#[tokio::test]
async fn groups_are_marked_for_what_is_known() -> Result<()> {
    let (e, api) = setup().await?;
    // The group list, while the platform is busy (429) in 乙群 and no longer
    // lets the bot see 丙群 (403): only 丙群 is marked.
    api.with_group(B, |g| g.member_refused = Some(429));
    api.with_group(C, |g| g.member_refused = Some(403));
    let later = AT + 3600;
    let page = e.handle(&text(1, OWNER, "/ads"), later).await?;
    let list = e
        .handle(&click(2, OWNER, &press(&page, "🏘 投放群組")), later)
        .await?;
    let mut names = labels(&list);
    names.sort();
    assert_eq!(
        names,
        [
            "« 返回",
            "❌ 丁群",
            "❌ 丙群 ⚠️無法發送",
            "❌ 乙群",
            "❌ 甲群"
        ]
    );
    // A post the platform refuses for something in it (400) is named for
    // that, not as a bot that may not post.
    api.with_group(B, |g| g.member_refused = None);
    api.with_group(A, |g| g.refuses = Some(400));
    api.refuse(B, true, false);
    place(&e, &["甲群", "乙群"], later).await?;
    pump(&e, later).await?;
    assert_eq!(row(&e, A).await?.2, "refused");
    assert_eq!(row(&e, B).await?.2, "cannot_send");
    let body = shown(&e.handle(&text(40, OWNER, "/ads"), later).await?);
    assert!(
        body.contains("⚠️ 甲群：平台拒收（請檢查廣告內容與按鈕網址，或機器人在群裡的發言權限）"),
        "{body}"
    );
    assert!(body.contains("⚠️ 乙群：無法發送（機器人被踢出、被禁言或不能發言）"));
    Ok(())
}

#[tokio::test]
async fn deselecting_or_switching_off_removes_the_ad() -> Result<()> {
    let (e, api) = setup().await?;
    // 丙群: the bot is a plain member (no pin, no delete right).
    api.set_bot(C, member());
    place(&e, &["甲群", "乙群", "丙群"], AT).await?;
    pump(&e, AT).await?;
    let (a, b, c) = (
        ad_in(&e, A).await?,
        ad_in(&e, B).await?,
        ad_in(&e, C).await?,
    );
    assert!(a > 0 && b > 0 && c > 0);
    assert_eq!(api.pinned(C), None);
    // Untick 乙群: its ad is unpinned and deleted; the others stay.
    let page = e.handle(&text(30, OWNER, "/ads"), AT).await?;
    let list = e
        .handle(&click(31, OWNER, &press(&page, "🏘 投放群組")), AT)
        .await?;
    let list = e
        .handle(&click(32, OWNER, &press(&list, "✅ 乙群")), AT)
        .await?;
    assert!(labels(&list).contains(&"❌ 乙群".to_owned()));
    pump(&e, AT).await?;
    let unpins = api.sent("unpinChatMessage", B);
    assert_eq!(unpins.len(), 1);
    assert_eq!(unpins[0]["message_id"], b);
    assert!(api.messages(B).is_empty());
    assert_eq!(api.pinned(B), None);
    assert_eq!(row(&e, B).await?.0, 0);
    assert_eq!(api.pinned(A), Some(a));
    assert!(api.messages(C).contains_key(&c));
    // Nothing more is done for 乙群.
    tick(&e, AT + 1800).await?;
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    assert!(api.sent("getChat", B).is_empty());
    // Two days later the ad is switched off: 甲群's is unpinned and deleted;
    // in 丙群 the bot may do neither (a bot deletes its own messages for 48
    // hours only), so it is only no longer looked after.
    let later = AT + 49 * 3600;
    let page = e.handle(&text(33, OWNER, "/ads"), later).await?;
    let page = e
        .handle(&click(34, OWNER, &press(&page, "⏸ 關閉群內廣告")), later)
        .await?;
    assert!(shown(&page).contains("📌 <b>群內廣告</b>: ❌ 關閉"));
    pump(&e, later).await?;
    assert_eq!(api.sent("unpinChatMessage", A).len(), 1);
    assert!(api.messages(A).is_empty());
    assert!(api.sent("unpinChatMessage", C).is_empty());
    assert!(api.sent("deleteMessages", C).is_empty() && api.sent("deleteMessage", C).is_empty());
    assert!(api.messages(C).contains_key(&c));
    assert_eq!(row(&e, A).await?.0, 0);
    assert_eq!(row(&e, C).await?.0, 0);
    // Off: the scheduler has nothing to check.
    let before = api.calls.lock().unwrap().len();
    tick(&e, later + 1800).await?;
    let calls = api.calls.lock().unwrap()[before..].to_vec();
    assert!(
        calls
            .iter()
            .all(|(m, _)| !matches!(m.as_str(), "sendMessage" | "pinChatMessage" | "getChat")),
        "{calls:?}"
    );
    // On again: fresh ads in the ticked groups (甲群, 丙群), not in 乙群.
    let page = e
        .handle(&click(35, OWNER, &press(&page, "✅ 開啟群內廣告")), later)
        .await?;
    pump(&e, later).await?;
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    assert_eq!(api.sent("sendMessage", C).len(), 2);
    assert_eq!(api.sent("sendMessage", B).len(), 1);
    // Unticked within 48 hours, a plain member's own ad is deleted (there
    // is no pin to take away).
    let fresh = ad_in(&e, C).await?;
    let list = e
        .handle(&click(36, OWNER, &press(&page, "🏘 投放群組")), later)
        .await?;
    e.handle(&click(37, OWNER, &press_group(&list, "✅ 丙群")), later)
        .await?;
    pump(&e, later).await?;
    assert!(!api.messages(C).contains_key(&fresh));
    assert!(api.sent("unpinChatMessage", C).is_empty());
    Ok(())
}

#[tokio::test]
async fn group_admins_have_no_switch_for_the_ad() -> Result<()> {
    let (e, api) = setup().await?;
    place(&e, &["甲群"], AT).await?;
    pump(&e, AT).await?;
    let ad = ad_in(&e, A).await?;
    // Whoever operates the bot in the group short of its owners (the
    // group's creator, here on the bot's 授權名單): the management panel has
    // no ad switch, and no settings module is about it.
    gouer::bot::operators::add(&e.db, &e.tenant, CREATOR, OWNER, AT).await?;
    let panel = e
        .handle(&click(30, CREATOR, &format!("manage:{A}")), AT)
        .await?;
    for (label, data) in buttons(&panel) {
        assert!(
            !["廣告", "广告", "Ad"].iter().any(|w| label.contains(w)) && !data.starts_with("ads:"),
            "{label} {data}"
        );
    }
    assert!(
        settings::modules()
            .iter()
            .all(|m| !matches!(m.key, "ads" | "group_ad")),
        "no module for the ad"
    );
    // /ads is the owners' only; in a group it says nothing.
    let error = e.handle(&text(31, CREATOR, "/ads"), AT).await.unwrap_err();
    assert_eq!(refusal(error), "此指令只限業主使用。");
    let group: Update = serde_json::from_value(json!({"update_id":32,"message":{
        "message_id":32,"date":AT,"chat":{"id":A,"type":"supergroup"},
        "from":{"id":CREATOR,"first_name":"C"},"text":"/ads"}}))?;
    assert!(e.handle(&group, AT).await?.is_empty());
    // The page's buttons refuse them too.
    let (_, revision) = ads::snapshot(&e.db, &e.tenant).await?;
    for data in [
        format!("ads:{revision}:goff:0"),
        format!("ads:{revision}:gpick:0:{A}"),
        format!("ads:{revision}:gtext:0"),
        format!("ads:{revision}:gchats:0"),
    ] {
        let error = e.handle(&click(33, CREATOR, &data), AT).await.unwrap_err();
        assert_eq!(refusal(error), "此指令只限業主使用。", "{data}");
    }
    // The ad carries link buttons only: nothing to press in the group.
    let sent = &api.sent("sendMessage", A)[0];
    for button in sent["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
    {
        assert!(button["url"].is_string() && button.get("callback_data").is_none());
    }
    // Still there, still pinned.
    assert!(ads::load(&e.db, &e.tenant).await?.group_ad.ready());
    assert_eq!(api.pinned(A), Some(ad));
    Ok(())
}

#[tokio::test]
async fn ad_settings_are_owner_only_and_revision_checked() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&text(1, OWNER, "/ads"), AT).await?;
    // Someone else: every group ad button is refused.
    for label in [
        "✏️ 廣告內容",
        "🔗 廣告按鈕",
        "🏘 投放群組",
        "✅ 開啟群內廣告",
    ] {
        let error = e
            .handle(&click(2, OTHER, &press(&page, label)), AT)
            .await
            .unwrap_err();
        assert_eq!(refusal(error), "此指令只限業主使用。", "{label}");
    }
    // On without a text: said why, nothing stored.
    let out = e
        .handle(&click(3, OWNER, &press(&page, "✅ 開啟群內廣告")), AT)
        .await?;
    assert_eq!(hint(&out), "請先設定群內廣告的文字，才能開啟。");
    assert!(!ads::load(&e.db, &e.tenant).await?.group_ad.enabled);
    // Bad text is explained, nothing is stored, the input stays open.
    e.handle(&click(4, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    for (id, update, reason) in [
        (
            5,
            say(
                5,
                OWNER,
                json!({"photo":[{"file_id":"p1","file_unique_id":"u1","width":1,"height":1}],"caption":"圖"}),
            ),
            "群內廣告只能是文字訊息，不能帶圖片或檔案。",
        ),
        (
            6,
            text(6, OWNER, &"長".repeat(1001)),
            "群內廣告文字需為 1 至 1000 字；傳「-」清除。",
        ),
        (
            7,
            text(7, OWNER, "   "),
            "群內廣告文字需為 1 至 1000 字；傳「-」清除。",
        ),
    ] {
        let error = e.handle(&update, AT).await.unwrap_err();
        assert_eq!(refusal(error), reason, "{id}");
    }
    assert!(ads::load(&e.db, &e.tenant).await?.group_ad.text.is_empty());
    let page = e.handle(&text(8, OWNER, &"長".repeat(1000)), AT).await?;
    assert_eq!(
        ads::load(&e.db, &e.tenant).await?.group_ad.text,
        "長".repeat(1000)
    );
    // Bad buttons likewise; six at most, 24 characters each.
    e.handle(&click(9, OWNER, &press(&page, "🔗 廣告按鈕")), AT)
        .await?;
    let seven = (1..=7)
        .map(|n| format!("B{n} | https://b{n}.example"))
        .collect::<Vec<_>>()
        .join("\n");
    for (id, input, reason) in [
        (10, seven.as_str(), "群內廣告按鈕最多 6 個。"),
        (
            11,
            &*format!("{} | https://long.example", "長".repeat(25)),
            "廣告按鈕文字需為 1 至 24 字。",
        ),
        (
            12,
            "官網 | http://insecure.example",
            "網址需以 https:// 或 tg:// 開頭，且不能有空白。",
        ),
        (
            13,
            "沒有網址",
            "廣告按鈕格式：每行一個「文字 | https://網址」，例如：官網 | https://example.com",
        ),
        // Links the platform would refuse when the ad is posted.
        (
            13,
            "官網 | https://",
            "按鈕網址不完整：https:// 後面要有網域（例如 https://example.com）；不能用 tg://user 連結。",
        ),
        (
            13,
            "官網 | https://localhost/a",
            "按鈕網址不完整：https:// 後面要有網域（例如 https://example.com）；不能用 tg://user 連結。",
        ),
        (
            13,
            "官網 | https://.example",
            "按鈕網址不完整：https:// 後面要有網域（例如 https://example.com）；不能用 tg://user 連結。",
        ),
        (
            13,
            "客服 | tg://user?id=5",
            "按鈕網址不完整：https:// 後面要有網域（例如 https://example.com）；不能用 tg://user 連結。",
        ),
    ] {
        let error = e.handle(&text(id, OWNER, input), AT).await.unwrap_err();
        assert_eq!(refusal(error), reason, "{input}");
    }
    assert!(
        ads::load(&e.db, &e.tenant)
            .await?
            .group_ad
            .buttons
            .is_empty()
    );
    let six = (1..=5)
        .map(|n| format!("B{n}｜https://b{n}.example:8443/x?y=1"))
        .chain(["B6｜tg://resolve?domain=b6_bot".to_owned()])
        .collect::<Vec<_>>()
        .join("\n");
    let page = e.handle(&text(14, OWNER, &six), AT).await?;
    assert!(shown(&page).contains("廣告按鈕: 6/6"));
    // A page drawn before another change: its changes are refused, its
    // group list (a view) still opens, from the current ads.
    let first = e.handle(&text(15, OWNER, "/ads"), AT).await?;
    let second = e.handle(&text(16, OWNER, "/ads"), AT).await?;
    e.handle(&click(17, OWNER, &press(&second, "✏️ 廣告內容")), AT)
        .await?;
    e.handle(&text(18, OWNER, "新文字"), AT).await?;
    for label in ["✅ 開啟群內廣告", "✏️ 廣告內容", "🔗 廣告按鈕"] {
        let error = e
            .handle(&click(19, OWNER, &press(&first, label)), AT)
            .await
            .unwrap_err();
        assert_eq!(
            refusal(error),
            "廣告內容剛被修改，請重新開啟 /ads 再操作。",
            "{label}"
        );
    }
    let list = e
        .handle(&click(20, OWNER, &press(&first, "🏘 投放群組")), AT)
        .await?;
    let picked = e
        .handle(&click(21, OWNER, &press(&list, "❌ 甲群")), AT)
        .await?;
    assert!(labels(&picked).contains(&"✅ 甲群".to_owned()));
    // A pick from the list drawn before that is refused.
    let error = e
        .handle(&click(23, OWNER, &press(&list, "❌ 乙群")), AT)
        .await
        .unwrap_err();
    assert_eq!(refusal(error), "廣告內容剛被修改，請重新開啟 /ads 再操作。");
    // A group that is not the bot's is refused.
    let (_, revision) = ads::snapshot(&e.db, &e.tenant).await?;
    let error = e
        .handle(
            &click(24, OWNER, &format!("ads:{revision}:gpick:0:-1009999999999")),
            AT,
        )
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        "這個群組已不在機器人的群組清單裡，請重新開啟 /ads。"
    );
    // An input opened before someone else's change is refused.
    let page = e.handle(&text(25, OWNER, "/ads"), AT).await?;
    e.handle(&click(26, OWNER, &press(&page, "🔗 廣告按鈕")), AT)
        .await?;
    let place = Scope {
        tenant: e.tenant.clone(),
        chat: 0,
    };
    let changed = Ads {
        group_ad: GroupAd {
            text: "別人改的".into(),
            buttons: vec![Sponsor {
                text: "別人".into(),
                url: "https://other.example".into(),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    e.db.put_settings(&place, "ads", &changed).await?;
    let error = e
        .handle(&text(27, OWNER, "我的 | https://mine.example"), AT)
        .await
        .unwrap_err();
    assert_eq!(refusal(error), "廣告內容剛被修改，請重新開啟 /ads 再操作。");
    assert_eq!(ads::load(&e.db, &e.tenant).await?, changed);
    // 「-」 clears the text and switches the ad off.
    let page = e.handle(&text(28, OWNER, "/ads"), AT).await?;
    let page = e
        .handle(&click(29, OWNER, &press(&page, "✅ 開啟群內廣告")), AT)
        .await?;
    assert!(ads::load(&e.db, &e.tenant).await?.group_ad.enabled);
    e.handle(&click(30, OWNER, &press(&page, "✏️ 廣告內容")), AT)
        .await?;
    let page = e.handle(&text(31, OWNER, "-"), AT).await?;
    let stored = ads::load(&e.db, &e.tenant).await?;
    assert!(stored.group_ad.text.is_empty() && !stored.group_ad.enabled);
    assert!(shown(&page).contains("內容: （尚未設定）"));
    // Every change is audited under the owner, with the ad.
    let audited: Vec<(String, String)> = sqlx::query_as(&e.db.sql(
        "SELECT action,body FROM audit_log WHERE tenant=? AND user_id=? AND action LIKE 'ads_group_%' ORDER BY created_at",
    ))
    .bind(&e.tenant)
    .bind(OWNER)
    .fetch_all(&e.db.pool)
    .await?;
    let mut actions: Vec<&str> = audited.iter().map(|(a, _)| a.as_str()).collect();
    actions.sort();
    assert_eq!(
        actions,
        [
            "ads_group_buttons",
            "ads_group_chats",
            "ads_group_on",
            "ads_group_text",
            "ads_group_text",
            "ads_group_text"
        ]
    );
    assert!(audited.iter().any(|(_, body)| {
        serde_json::from_str::<Value>(body).is_ok_and(|b| b["group_ad"]["text"] == "新文字")
    }));
    Ok(())
}

#[tokio::test]
async fn the_group_ad_pages_read_in_three_languages() -> Result<()> {
    let (e, api) = setup().await?;
    api.set_bot(B, admin(false, true));
    place(&e, &["甲群", "乙群"], AT).await?;
    pump(&e, AT).await?;
    // Many groups: the list turns pages, 20 a page.
    for n in 0..25i64 {
        let chat = -1_001_000_000_100 - n;
        sqlx::query(&e.db.sql(
            "INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'supergroup',?,?)",
        ))
        .bind(&e.tenant)
        .bind(chat)
        .bind(format!("群{n:02}"))
        .bind(CREATOR)
        .execute(&e.db.pool)
        .await?;
    }
    for (language, words, missing, prompts, turn) in [
        (
            "zh-CN",
            [
                "📌 <b>群内广告</b>: ✅ 开启",
                "⚠️ 乙群：缺置顶权限（照样发，不置顶；被删不会补回）",
                "广告按钮: 2/6\n投放群组: 2 个",
            ],
            ["群內廣告", "投放群組", "缺置頂"],
            ["当前内容", "当前按钮"],
            ["下一页 »", "« 上一页", "« 返回"],
        ),
        (
            "en",
            [
                "📌 <b>Group ad</b>: ✅ On",
                "⚠️ 乙群: cannot pin (sent unpinned; not put back if deleted)",
                "Ad buttons: 2/6\nGroups: 2",
            ],
            ["群内广告", "群內廣告", "投放"],
            ["Current text", "Current buttons"],
            ["Next »", "« Previous", "« Back"],
        ),
        (
            "zh-TW",
            [
                "📌 <b>群內廣告</b>: ✅ 開啟",
                "⚠️ 乙群：缺置頂權限（照樣發，不置頂；被刪不會補回）",
                "廣告按鈕: 2/6\n投放群組: 2 個",
            ],
            ["群内广告", "投放群组", "缺置顶"],
            ["目前內容", "目前按鈕"],
            ["下一頁 »", "« 上一頁", "« 返回"],
        ),
    ] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
            .await?;
        let page = e.handle(&text(40, OWNER, "/ads"), AT).await?;
        let body = shown(&page);
        for word in words {
            assert!(body.contains(word), "{language}: {word}\n{body}");
        }
        for word in missing {
            assert!(!body.contains(word), "{language}: {word}\n{body}");
        }
        short_callbacks(&page);
        // The page's labels are all in the reader's language.
        let names = labels(&page);
        if language == "en" {
            for label in &names {
                assert!(
                    !label
                        .chars()
                        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                    "{label}"
                );
            }
        }
        // The two prompts (ad text, ad buttons), then both pages of the list;
        // they come after 首頁文案's two keys since 10-04.
        for (index, head) in [(5, prompts[0]), (6, prompts[1])] {
            let prompt = e
                .handle(&click(41, OWNER, &press(&page, &names[index])), AT)
                .await?;
            assert!(shown(&prompt).starts_with(head), "{}", shown(&prompt));
            short_callbacks(&prompt);
        }
        let list = e
            .handle(&click(42, OWNER, &press(&page, &names[7])), AT)
            .await?;
        short_callbacks(&list);
        // 29 groups: 20 on the first page, then the page turn and 返回.
        let first = labels(&list);
        assert_eq!(first.len(), 22, "{first:?}");
        assert_eq!(first[20..], [turn[0], turn[2]]);
        let second = e
            .handle(&click(43, OWNER, &press(&list, turn[0])), AT)
            .await?;
        short_callbacks(&second);
        let rest = labels(&second);
        assert_eq!(rest.len(), 11, "{rest:?}");
        assert_eq!(rest[9..], [turn[1], turn[2]]);
        assert!(
            rest[..9]
                .iter()
                .all(|l| l.starts_with("✅ ") || l.starts_with("❌ ")),
            "{rest:?}"
        );
        let heading = shown(&second);
        assert!(
            heading.contains(match language {
                "en" => "2 ticked · page 2/2",
                "zh-CN" => "已勾选 2 个 · 第 2/2 页",
                _ => "已勾選 2 個 · 第 2/2 頁",
            }),
            "{heading}"
        );
    }
    Ok(())
}

// ---- 09-29 細節修正二 (AD 步驟發現：網址要有主機名稱) ----------------------

#[tokio::test]
async fn a_button_link_the_platform_would_refuse_is_left_out() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = Scope {
        tenant: e.tenant.clone(),
        chat: 0,
    };
    let ad = |buttons: Vec<Sponsor>| Ads {
        group_ad: GroupAd {
            enabled: true,
            text: "本群廣告位招商".into(),
            entities: vec![],
            buttons,
            ..Default::default()
        },
        group_ad_chats: vec![A],
        ..Default::default()
    };
    let button = |text: &str, url: &str| Sponsor {
        text: text.into(),
        url: url.into(),
    };
    // Stored before links needed a host: 「https://」 alone.
    e.db.put_settings(
        &scope,
        "ads",
        &ad(vec![
            button("壞的", "https://"),
            button("好的", "https://ok.example"),
        ]),
    )
    .await?;
    tick(&e, AT).await?;
    let sent = api.sent("sendMessage", A);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["reply_markup"]["inline_keyboard"],
        json!([[{"text":"好的","url":"https://ok.example"}]])
    );
    // Typed now, the same link is refused with the reason.
    let error = ads::parse_ad_buttons("壞的 | https://").unwrap_err();
    assert!(
        error_text(&error, "zh-CN")
            .unwrap_or_default()
            .contains("https:// 后面要有域名"),
        "{error}"
    );
    Ok(())
}

/// The callback of the button that carries `action` (two rows share 「否」).
fn action(effects: &[Effect], action: &str) -> String {
    buttons(effects)
        .into_iter()
        .map(|(_, data)| data)
        .find(|data| data.split(':').nth(2) == Some(action))
        .unwrap_or_else(|| panic!("no {action}: {:?}", buttons(effects)))
}

// 自動刪除 (10-04): the ad is taken out when its time is up and not put back.
#[tokio::test]
async fn an_ad_with_a_delete_time_is_taken_out_and_not_put_back() -> Result<()> {
    let (e, api) = setup().await?;
    let page = place(&e, &["甲群"], AT).await?;
    // Both start at 否, each with its own typed time.
    assert!(shown(&page).contains("自動刪除: 否\n下次發送: 否"));
    let all = labels(&page);
    assert!(all.contains(&"✏️ 自訂刪除時間".to_owned()), "{all:?}");
    assert!(all.contains(&"✏️ 自訂下次發送時間".to_owned()), "{all:?}");
    assert_eq!(all.iter().filter(|l| *l == "✅ 否").count(), 2);
    short_callbacks(&page);
    let prompt = e
        .handle(&click(40, OWNER, &press(&page, "✏️ 自訂刪除時間")), AT)
        .await?;
    assert!(shown(&prompt).contains("目前的自動刪除: 否"));
    // Out of range, or not a time: refused, nothing changes.
    for bad in ["10秒", "31天", "很久"] {
        let error = e.handle(&text(41, OWNER, bad), AT).await.unwrap_err();
        assert!(refusal(error).contains("1 分鐘至 30 天"), "{bad}");
    }
    let page = e.handle(&text(42, OWNER, "1小時"), AT).await?;
    assert!(shown(&page).contains("自動刪除: 發出後 1 小時\n下次發送: 否"));
    assert!(labels(&page).contains(&"✅ ✏️ 自訂（1 小時）".to_owned()));
    assert_eq!(
        labels(&page).iter().filter(|l| *l == "✅ 否").count(),
        1,
        "{:?}",
        labels(&page)
    );
    short_callbacks(&page);
    pump(&e, AT).await?;
    let a = ad_in(&e, A).await?;
    assert_eq!(api.pinned(A), Some(a));
    // Before its time the checks leave it alone.
    tick(&e, AT + 3599).await?;
    assert_eq!(ad_in(&e, A).await?, a);
    assert!(api.messages(A).contains_key(&a));
    // Its time is up: unpinned and deleted, and not posted again.
    tick(&e, AT + 3600).await?;
    assert_eq!(ad_in(&e, A).await?, 0);
    assert!(api.messages(A).is_empty());
    assert_eq!(api.pinned(A), None);
    assert_eq!(row(&e, A).await?.2, "");
    for later in [AT + 5400, AT + 7200, AT + 3 * 86400] {
        tick(&e, later).await?;
    }
    assert_eq!(api.sent("sendMessage", A).len(), 1);
    // Off and on again: a fresh one, with its own hour.
    let at = AT + 3 * 86400;
    let page = e.handle(&text(43, OWNER, "/ads"), at).await?;
    let page = e
        .handle(&click(44, OWNER, &press(&page, "⏸ 關閉群內廣告")), at)
        .await?;
    e.handle(&click(45, OWNER, &press(&page, "✅ 開啟群內廣告")), at)
        .await?;
    pump(&e, at).await?;
    let fresh = ad_in(&e, A).await?;
    assert!(fresh > 0 && fresh != a);
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    tick(&e, at + 3600).await?;
    assert!(api.messages(A).is_empty());
    // Back to 否 while it rests: the ad returns and stays.
    let page = e.handle(&text(46, OWNER, "/ads"), at + 3600).await?;
    let page = e
        .handle(&click(47, OWNER, &action(&page, "gdel0")), at + 3600)
        .await?;
    assert!(shown(&page).contains("自動刪除: 否"));
    pump(&e, at + 3600).await?;
    let kept = ad_in(&e, A).await?;
    assert!(kept > 0);
    tick(&e, at + 3600 + 5 * 86400).await?;
    assert_eq!(ad_in(&e, A).await?, kept);
    assert_eq!(api.sent("sendMessage", A).len(), 3);
    Ok(())
}

// 下次發送 (10-04): a fresh ad when the next one is due, with or without a
// delete time before it.
#[tokio::test]
async fn the_next_ad_is_posted_when_it_is_due() -> Result<()> {
    let (e, api) = setup().await?;
    let page = place(&e, &["甲群"], AT).await?;
    e.handle(&click(40, OWNER, &action(&page, "gdel")), AT)
        .await?;
    let page = e.handle(&text(41, OWNER, "1h"), AT).await?;
    let prompt = e
        .handle(&click(42, OWNER, &action(&page, "gnext")), AT)
        .await?;
    assert!(shown(&prompt).contains("目前的下次發送: 否"));
    let page = e.handle(&text(43, OWNER, "6小時"), AT).await?;
    assert!(shown(&page).contains("自動刪除: 發出後 1 小時\n下次發送: 發出後 6 小時 重新發一則"));
    assert!(labels(&page).contains(&"✅ ✏️ 自訂（6 小時）".to_owned()));
    pump(&e, AT).await?;
    let first = ad_in(&e, A).await?;
    // Deleted after its hour; nothing until the sixth.
    tick(&e, AT + 3600).await?;
    assert!(api.messages(A).is_empty());
    tick(&e, AT + 6 * 3600 - 1).await?;
    assert_eq!(api.sent("sendMessage", A).len(), 1);
    // The next one: posted and pinned, and deleted after its own hour.
    let second_at = AT + 6 * 3600;
    tick(&e, second_at).await?;
    let second = ad_in(&e, A).await?;
    assert!(second > 0 && second != first);
    assert_eq!(api.pinned(A), Some(second));
    assert_eq!(api.sent("sendMessage", A).len(), 2);
    tick(&e, second_at + 3600).await?;
    assert!(api.messages(A).is_empty());
    // 自動刪除 back to 否: the ad returns at once, and from then on each
    // one stays until the next takes its place (the old one is deleted).
    let at = second_at + 3600;
    let page = e.handle(&text(44, OWNER, "/ads"), at).await?;
    e.handle(&click(45, OWNER, &action(&page, "gdel0")), at)
        .await?;
    pump(&e, at).await?;
    let third = ad_in(&e, A).await?;
    assert!(third > 0);
    tick(&e, at + 6 * 3600 - 1).await?;
    assert_eq!(ad_in(&e, A).await?, third);
    tick(&e, at + 6 * 3600).await?;
    let fourth = ad_in(&e, A).await?;
    assert!(fourth > 0 && fourth != third);
    assert_eq!(
        api.messages(A).keys().copied().collect::<Vec<_>>(),
        vec![fourth]
    );
    assert_eq!(api.pinned(A), Some(fourth));
    assert_eq!(api.sent("sendMessage", A).len(), 4);
    // 下次發送 back to 否: this one stays for good.
    let at = at + 6 * 3600;
    let page = e.handle(&text(46, OWNER, "/ads"), at).await?;
    let page = e
        .handle(&click(47, OWNER, &action(&page, "gnext0")), at)
        .await?;
    assert!(shown(&page).contains("自動刪除: 否\n下次發送: 否"));
    tick(&e, at + 10 * 86400).await?;
    assert_eq!(ad_in(&e, A).await?, fourth);
    assert_eq!(api.sent("sendMessage", A).len(), 4);
    Ok(())
}

// Ads saved before 10-04 read as they did, and are stored without the two
// times while both are 否.
// ---- 平台廣告 (10-10) ---------------------------------------------------------

/// Whoever bought the clone below.
const BUYER: i64 = 60;
/// A clone of `main`, bought by BUYER and made on it, serving 丙群 and 丁群
/// (on the same platform, with its own tenant).
async fn clone_of(main: &Engine) -> Result<Engine> {
    let clone = Engine {
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        lookups: Arc::default(),
        ..main.clone()
    };
    sqlx::query(&clone.db.sql(
        "INSERT INTO child_bots (id,owner_id,token_ciphertext,database_ciphertext,state,created_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&clone.tenant)
    .bind(BUYER)
    .bind("sealed")
    .bind("")
    .bind("active")
    .bind(AT)
    .execute(&clone.db.pool)
    .await?;
    clones::put_meta(
        &clone.db,
        &clone.tenant,
        &clones::Meta {
            main: main.tenant.clone(),
            ..Default::default()
        },
    )
    .await?;
    for chat in [C, D] {
        clone.bind(chat, BUYER).await?;
    }
    for user in [OWNER, BUYER] {
        clone
            .db
            .set_preferences(&clone.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    Ok(clone)
}

/// 平台廣告 (10-10, the user: 「主機器人設一次『平台廣告』全部克隆自動帶上」;
/// 「這個廣告投放能力是原委者的權限」): off as it starts; switched on on the
/// deployment's own /ads, its group ad goes to every group a clone serves
/// and follows its changes, and its buyer has no page for it. A clone given
/// an ad of its own keeps that one instead.
#[tokio::test]
async fn the_platform_ad_goes_to_every_group_of_a_clone_once_switched_on() -> Result<()> {
    let (main, api) = setup().await?;
    let clone = clone_of(&main).await?;
    place(&main, &["甲群"], AT).await?;
    pump(&main, AT).await?;
    assert!(ad_in(&main, A).await? > 0);
    api.calls.lock().unwrap().clear();
    // Off as it starts: the clone carries nothing, round after round.
    tick(&clone, AT).await?;
    for chat in [C, D] {
        assert!(api.sent("sendMessage", chat).is_empty());
    }
    assert_eq!(
        ads::effective(&clone.db, &clone.tenant).await?,
        ads::load(&clone.db, &clone.tenant).await?
    );
    // The buyer has no page for it, on the clone or on the main bot.
    for bot in [&clone, &main] {
        let error = bot.handle(&text(30, BUYER, "/ads"), AT).await.unwrap_err();
        assert_eq!(refusal(error), "此指令只限業主使用。");
    }
    // Switched on from the main bot's page: each group the clone serves
    // gets the main bot's ad, pinned, at the clone's next run.
    let page = main.handle(&text(31, OWNER, "/ads"), AT).await?;
    assert!(shown(&page).contains("平台廣告（克隆機器人）"));
    let page = main
        .handle(&click(32, OWNER, &press(&page, "🧬 克隆群內廣告 ❌")), AT)
        .await?;
    assert!(labels(&page).contains(&"🧬 克隆群內廣告 ✅".to_owned()));
    assert!(ads::load(&main.db, &main.tenant).await?.platform.groups);
    pump(&clone, AT).await?;
    for chat in [C, D] {
        let sent = api.sent("sendMessage", chat);
        assert_eq!(sent.len(), 1, "{chat}: {sent:?}");
        assert_eq!(sent[0]["text"], "本群廣告位招商，聯繫客服");
        assert_eq!(api.pinned(chat), Some(ad_in(&clone, chat).await?));
    }
    // The main bot's own groups are as it ticked them.
    assert!(api.sent("sendMessage", B).is_empty());
    assert!(ad_in(&main, A).await? > 0);
    // A change on the main bot reaches the clone's groups, in place.
    let page = main.handle(&text(33, OWNER, "/ads"), AT + 60).await?;
    main.handle(&click(34, OWNER, &press(&page, "✏️ 廣告內容")), AT + 60)
        .await?;
    main.handle(&text(35, OWNER, "平台新廣告"), AT + 60).await?;
    pump(&clone, AT + 60).await?;
    for chat in [C, D] {
        let now = api.messages(chat);
        assert_eq!(now.len(), 1, "{now:?}");
        assert!(now.values().all(|shown| shown == "平台新廣告"), "{now:?}");
    }
    // The clone's page, 原委者's alone, says what it carries; an ad of its
    // own, even switched off, keeps the platform's out of its groups.
    let page = clone.handle(&text(36, OWNER, "/ads"), AT + 120).await?;
    assert!(
        shown(&page).contains("這台是克隆機器人"),
        "{}",
        shown(&page)
    );
    assert!(!labels(&page).iter().any(|label| label.contains("🧬")));
    clone
        .handle(&click(37, OWNER, &press(&page, "✏️ 廣告內容")), AT + 120)
        .await?;
    clone
        .handle(&text(38, OWNER, "這台自己的廣告"), AT + 120)
        .await?;
    pump(&clone, AT + 120).await?;
    for chat in [C, D] {
        assert!(api.messages(chat).is_empty(), "{:?}", api.messages(chat));
    }
    // Cleared again, it carries the platform's once more; switched off on
    // the main bot, that goes too.
    let page = clone.handle(&text(39, OWNER, "/ads"), AT + 180).await?;
    clone
        .handle(&click(40, OWNER, &press(&page, "✏️ 廣告內容")), AT + 180)
        .await?;
    clone.handle(&text(41, OWNER, "-"), AT + 180).await?;
    pump(&clone, AT + 180).await?;
    assert_eq!(api.messages(C).len(), 1);
    let page = main.handle(&text(42, OWNER, "/ads"), AT + 240).await?;
    main.handle(
        &click(43, OWNER, &press(&page, "🧬 克隆群內廣告 ✅")),
        AT + 240,
    )
    .await?;
    pump(&clone, AT + 240).await?;
    for chat in [C, D] {
        assert!(api.messages(chat).is_empty(), "{:?}", api.messages(chat));
    }
    assert!(ad_in(&main, A).await? > 0);
    // A click forged on a clone switches nothing: the switches are the
    // deployment's own bot's.
    let (_, revision) = ads::snapshot(&clone.db, &clone.tenant).await?;
    assert!(
        clone
            .handle(&click(44, OWNER, &format!("ads:{revision}:pgroups:0")), AT)
            .await
            .is_err()
    );
    Ok(())
}

/// …and so does its start screen: the sponsors, the help channel and the
/// start text, each where the clone has none of its own.
#[tokio::test]
async fn the_platform_start_screen_fills_what_a_clone_has_not_set() -> Result<()> {
    let (main, _) = setup().await?;
    let clone = clone_of(&main).await?;
    main.db
        .put_settings(
            &Scope {
                tenant: main.tenant.clone(),
                chat: 0,
            },
            "ads",
            &Ads {
                sponsors: vec![Sponsor {
                    text: "平台贊助".into(),
                    url: "https://sponsor.example".into(),
                }],
                official: "https://t.me/platform_help".into(),
                ..Default::default()
            },
        )
        .await?;
    let start = |bot: &Engine, id: i64| {
        let bot = bot.clone();
        async move {
            let effects = bot.handle(&text(id, BUYER, "/start"), AT).await?;
            anyhow::Ok(format!(
                "{}\n{}",
                shown(&effects),
                screen(&effects).body["reply_markup"]
            ))
        }
    };
    // Off: the clone's start screen is its own, bare.
    let bare = start(&clone, 50).await?;
    assert!(
        !bare.contains("平台贊助") && !bare.contains("platform_help"),
        "{bare}"
    );
    // On: it carries the main bot's.
    let page = main.handle(&text(51, OWNER, "/ads"), AT).await?;
    main.handle(&click(52, OWNER, &press(&page, "🧬 克隆首頁 ❌")), AT)
        .await?;
    let carried = start(&clone, 53).await?;
    assert!(
        carried.contains("平台贊助") && carried.contains("platform_help"),
        "{carried}"
    );
    // What the clone was given of its own stands; the rest is still carried.
    clone
        .db
        .put_settings(
            &Scope {
                tenant: clone.tenant.clone(),
                chat: 0,
            },
            "ads",
            &Ads {
                sponsors: vec![Sponsor {
                    text: "這台的贊助".into(),
                    url: "https://own.example".into(),
                }],
                ..Default::default()
            },
        )
        .await?;
    let own = start(&clone, 54).await?;
    assert!(
        own.contains("這台的贊助") && !own.contains("平台贊助") && own.contains("platform_help"),
        "{own}"
    );
    // The main bot's own start screen never changes by it.
    let main_start = start(&main, 55).await?;
    assert!(main_start.contains("平台贊助"), "{main_start}");
    Ok(())
}

#[test]
fn the_two_times_are_left_out_of_what_is_stored_while_off() {
    let ad: gouer::bot::ads::GroupAd =
        serde_json::from_value(json!({"enabled":true,"text":"x"})).unwrap();
    assert_eq!((ad.delete_after, ad.repeat_every), (0, 0));
    assert_eq!(ad.life(), None);
    let stored = serde_json::to_value(&ad).unwrap();
    assert!(stored.get("delete_after").is_none() && stored.get("repeat_every").is_none());
    let ad = gouer::bot::ads::GroupAd {
        delete_after: 7200,
        repeat_every: 3600,
        ..ad
    };
    assert_eq!(ad.life(), Some(3600));
    assert_eq!(serde_json::to_value(&ad).unwrap()["delete_after"], 7200);
}
