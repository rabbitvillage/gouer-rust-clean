//! AI 助手 (09-28, 整合計畫步驟 11): members @mention the bot and the AI
//! answers in the group (only an @mention asks: no trigger words, no "reply
//! to go on", 09-28 使用者逐項核對). Switching it on needs the owners' AI
//! chat; the limits are said once and never reach the model; answers reply
//! in plain text and are remembered per member; streaming edits a
//! placeholder and stops at the platform's rate limit; failures are
//! explained; stickers and dice follow the answer's markers; the daily
//! fortune; a newcomer under AI review; interrupted work; the page, the
//! sticker library and clearing the memory. Models and the platform are
//! stand-ins.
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
    engagement::aichat,
    model::{Effect, Update},
    moderation::ai::{self, AiError, ChatOptions, ChatTurn, Models, Service, ServiceConfig},
    runtime,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;
const FRIEND: i64 = 43;
const THIRD: i64 = 44;
const FOURTH: i64 = 45;
const BOT: i64 = 99;
/// The deployment's ENCRYPTION_KEY in these tests.
const SECRET: [u8; 32] = [7; 32];
/// A valid TRON address (tests/queries.rs).
const TRON: &str = "TA4Wt1DUCqz6YegbnsmqsWC5uUfbdBqPxm";
/// OWNER is the bot's owner; the group notices are in Simplified Chinese and
/// the host's day is Shanghai's, as in production.
fn environment() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe {
        std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string());
        std::env::set_var("GOUER_DEFAULT_LANGUAGE", "zh-CN");
        std::env::set_var("GOUER_DEFAULT_TIMEZONE", "Asia/Shanghai");
    });
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sent: Mutex<i64>,
    group_edits: Mutex<usize>,
    /// The group edits (counted from 1) answered 429 with retry_after 30.
    limited: Mutex<Vec<usize>>,
    /// Methods refused (400); `final` is a group edit without the cursor
    /// (an answer's last edit, or the explanation in its place).
    refused: Mutex<Vec<&'static str>>,
}
impl Api {
    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    /// The calls since `from` (an earlier `len`).
    fn since(&self, from: usize) -> Vec<(String, Value)> {
        self.calls()[from..].to_vec()
    }
    fn len(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    /// The id the platform gave the last message sent.
    fn last_sent(&self) -> i64 {
        50 + *self.sent.lock().unwrap() - 1
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let refused = self.refused.lock().unwrap().clone();
        let last_edit = method == "editMessageText"
            && body["chat_id"] == CHAT
            && !body["text"].as_str().unwrap_or_default().ends_with('▌');
        if refused.contains(&method) || (last_edit && refused.contains(&"final")) {
            return Err(ApiError::Rejected {
                code: 400,
                retry_after: None,
            });
        }
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64().unwrap_or(0) {
                OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                id @ (ADMIN | BOT) => json!({"status":"administrator","user":{"id":id},
                    "can_delete_messages":true,"can_restrict_members":true}),
                id => json!({"status":"member","user":{"id":id}}),
            },
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"测试群","permissions":{"can_send_messages":true}})
            }
            "sendMessage" | "sendSticker" | "sendDice" => {
                let mut sent = self.sent.lock().unwrap();
                let id = 50 + *sent;
                *sent += 1;
                json!({"message_id":id,"date":AT})
            }
            "editMessageText" if body["chat_id"] == CHAT => {
                let mut edits = self.group_edits.lock().unwrap();
                *edits += 1;
                if self.limited.lock().unwrap().contains(&*edits) {
                    return Err(ApiError::Rejected {
                        code: 429,
                        retry_after: Some(30),
                    });
                }
                json!(true)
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

/// The models: screening says an ad when the text has 广告; chat answers
/// from the script, else 「答：<question>」; streamed in `pieces`, after
/// `delay` (real time), and failing with `fail_after` once streamed.
struct Brain {
    answers: Mutex<VecDeque<Result<String, AiError>>>,
    pieces: usize,
    pause: Duration,
    delay: Mutex<Duration>,
    fail_after: Mutex<Option<AiError>>,
    asked: Mutex<Vec<Vec<ChatTurn>>>,
    options: Mutex<Vec<(ChatOptions, bool)>>,
}
impl Brain {
    fn new(pieces: usize, pause: Duration) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::default(),
            pieces,
            pause,
            delay: Mutex::default(),
            fail_after: Mutex::default(),
            asked: Mutex::default(),
            options: Mutex::default(),
        })
    }
    fn script(&self, answers: impl IntoIterator<Item = Result<String, AiError>>) {
        self.answers.lock().unwrap().extend(answers);
    }
    fn asked(&self) -> Vec<Vec<ChatTurn>> {
        self.asked.lock().unwrap().clone()
    }
    fn last_turns(&self) -> Vec<ChatTurn> {
        self.asked().last().cloned().unwrap_or_default()
    }
}
#[async_trait]
impl Models for Brain {
    fn screen_model(&self) -> String {
        "jev-1.13".into()
    }
    fn review_models(&self) -> Vec<String> {
        vec![]
    }
    async fn screen(&self, text: &str) -> Option<f64> {
        Some(if text.contains("广告") { 0.95 } else { 0.1 })
    }
    async fn review(&self, _: &str, _: &str) -> Option<(bool, i64, String)> {
        None
    }
    fn chat_model(&self) -> String {
        "chat-fake".into()
    }
    async fn chat(
        &self,
        turns: &[ChatTurn],
        options: ChatOptions,
        partial: Option<&tokio::sync::watch::Sender<String>>,
    ) -> Result<String, AiError> {
        self.asked.lock().unwrap().push(turns.to_vec());
        self.options
            .lock()
            .unwrap()
            .push((options, partial.is_some()));
        let delay = *self.delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let scripted = self.answers.lock().unwrap().pop_front();
        let answer = scripted.unwrap_or_else(|| {
            Ok(format!(
                "答：{}",
                turns.last().map(|t| t.content.as_str()).unwrap_or_default()
            ))
        })?;
        if let Some(partial) = partial {
            let chars: Vec<char> = answer.chars().collect();
            let pieces = self.pieces.max(1);
            for i in 1..=pieces {
                partial.send_replace(chars[..chars.len() * i / pieces].iter().collect());
                tokio::time::sleep(self.pause).await;
            }
        }
        let failed = self.fail_after.lock().unwrap().take();
        match failed {
            Some(error) => Err(error),
            None => Ok(answer),
        }
    }
}

async fn setup_with(brain: Arc<Brain>, service_on: bool) -> Result<(Engine, Arc<Api>)> {
    environment();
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
        ai: Arc::new(
            Service::with_models(SECRET, brain as Arc<dyn Models>)
                .with_chat_pace(Duration::from_millis(20)),
        ),
    };
    e.bind(CHAT, OWNER).await?;
    // The administrator ADMIN manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, 0).await?;
    e.bind(OTHER, OWNER).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    set(&e, json!({"enabled":true})).await?;
    if service_on {
        switch_on(&e, ServiceConfig::default()).await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
async fn setup() -> Result<(Engine, Arc<Api>, Arc<Brain>)> {
    let brain = Brain::new(1, Duration::ZERO);
    let (e, api) = setup_with(brain.clone(), true).await?;
    Ok((e, api, brain))
}
/// The owners' AI service, filled in and switched on (`config` otherwise).
async fn switch_on(e: &Engine, config: ServiceConfig) -> Result<()> {
    let config = ServiceConfig {
        enabled: true,
        key: e.ai.seal(&e.tenant, "sk-test-key-0000")?,
        key_hint: "0000".into(),
        ..config
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await
}
/// The group's AI assistant: `fields` over the defaults.
async fn set(e: &Engine, fields: Value) -> Result<()> {
    let mut value = serde_json::to_value(aichat::Settings::default())?;
    let stored: Value = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
    for (k, v) in stored.as_object().into_iter().flatten() {
        value[k] = v.clone();
    }
    for (k, v) in fields.as_object().unwrap() {
        value[k] = v.clone();
    }
    e.db.put_settings(&e.scope(CHAT), aichat::MODULE, &value)
        .await
}
/// Mention entities for every `@name` in `text` (UTF-16 offsets).
fn mentions(text: &str) -> Vec<Value> {
    let mut found = vec![];
    for (at, _) in text.match_indices('@') {
        let name: String = text[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if name.len() >= 4 {
            found.push(json!({"type":"mention","offset":text[..at].encode_utf16().count(),"length":name.len() + 1}));
        }
    }
    found
}
fn message_at(id: i64, from: i64, text: &str, date: i64) -> Value {
    message_in(CHAT, id, from, text, date)
}
fn message_in(chat: i64, id: i64, from: i64, text: &str, date: i64) -> Value {
    json!({"message_id":id,"date":date,"chat":{"id":chat,"type":"supergroup","title":"测试群"},
        "from":{"id":from,"first_name":"Mem"},"text":text,"entities":mentions(text)})
}
fn update(id: i64, message: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn said(id: i64, from: i64, text: &str) -> Update {
    update(id, message_at(id, from, text, AT))
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn private(id: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"O"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    update(id, message)
}
/// The queued answers and fortunes: (id, body, depends_on).
async fn chat_jobs(e: &Engine) -> Result<Vec<(String, Value, String)>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(&e.db.sql(
            "SELECT id,body,depends_on FROM jobs WHERE tenant=? AND kind='ai_chat' ORDER BY id",
        ))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, body, parent)| (id, serde_json::from_str(&body).unwrap(), parent))
        .collect())
}
/// Run every job due at `at`.
async fn run_all(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        runtime::execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
/// Run every job due now, for real: the clock goes on while the model thinks.
async fn run_now(e: &Engine) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, gouer::db::now()).await? {
        runtime::execute_job(e, &job).await?;
    }
    Ok(())
}
/// The questions (`user`) or answers (`assistant`) on record here.
async fn turns(e: &Engine, chat: i64, role: &str) -> Result<Vec<(i64, i64, i64, String)>> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT message_id,user_id,reply_to,content FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role=? ORDER BY message_id",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .bind(role)
    .fetch_all(&e.db.pool)
    .await?)
}
/// When the message's deletion is due.
async fn deletion_of(e: &Engine, message: i64) -> Result<i64> {
    Ok(deletions(e)
        .await?
        .into_iter()
        .find(|(m, _)| *m == message)
        .expect("a deletion")
        .1)
}
/// The `:final` edit queued for the answer to `message`: (effect, due).
async fn final_edit(e: &Engine, message: i64) -> Result<(Effect, i64)> {
    let (body, due): (String, i64) = sqlx::query_as(
        &e.db
            .sql("SELECT body,due_at FROM jobs WHERE tenant=? AND id=? AND kind='telegram'"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:aichat:{CHAT}:{message}:final", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    Ok((serde_json::from_str(&body)?, due))
}
/// Queued deletions: (message id, due).
async fn deletions(e: &Engine) -> Result<Vec<(i64, i64)>> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as(&e.db.sql(
            "SELECT body,due_at FROM jobs WHERE tenant=? AND kind='telegram' ORDER BY due_at,id",
        ))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(body, due)| {
            let effect: Effect = serde_json::from_str(&body).ok()?;
            (effect.method == "deleteMessages")
                .then(|| (effect.body["message_ids"][0].as_i64().unwrap_or(0), due))
        })
        .collect())
}
fn texts(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str().map(str::to_owned))
        .collect()
}
fn of(calls: &[(String, Value)], method: &str) -> Vec<Value> {
    calls
        .iter()
        .filter(|(m, _)| m == method)
        .map(|(_, b)| b.clone())
        .collect()
}
fn callbacks(effect: &Effect) -> Vec<String> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| row.as_array().unwrap())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
/// The page among the effects (a menu), or the one edited in place.
fn page(effects: &[Effect], api: &Api) -> Effect {
    if let Some(page) = effects
        .iter()
        .rev()
        .find(|e| e.body.get("reply_markup").is_some())
    {
        return page.clone();
    }
    let body = of(&api.calls(), "editMessageText")
        .into_iter()
        .rev()
        .find(|b| b.get("reply_markup").is_some())
        .expect("a page");
    Effect::new("editMessageText", body)
}

#[tokio::test]
async fn the_assistant_cannot_be_switched_on_before_the_owners_fill_in_the_api() -> Result<()> {
    let brain = Brain::new(1, Duration::ZERO);
    let (e, api) = setup_with(brain, false).await?;
    set(&e, json!({"enabled":false})).await?;
    let on = format!("s:{CHAT}:aichat:enabled:true");
    let enabled = |e: &Engine| {
        let e = e.clone();
        async move {
            let value: Value = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
            Ok::<_, anyhow::Error>(value["enabled"] == true)
        }
    };
    let refusal = "AI 助手需要 AI 聊天：请业主先在私聊发 /ai 填入 API、设置聊天模型并开启总开关。";
    // Nothing filled in: the switch is shown on, then restored with why.
    let effects = e.handle(&click(1, OWNER, &on), AT).await?;
    assert!(texts(&effects).iter().any(|t| t == refusal), "{effects:?}");
    assert!(!enabled(&e).await?);
    let shown = page(&effects, &api);
    let text = shown.body["text"].as_str().unwrap();
    assert!(text.contains("/ai") && text.contains("❌ 关闭"), "{text}");
    // Filled in and switched on: the same button works.
    switch_on(&e, ServiceConfig::default()).await?;
    e.handle(&click(2, OWNER, &on), AT).await?;
    assert!(enabled(&e).await?);
    // Without a chat model, or with a daily limit of 0, it cannot be switched
    // on again.
    for (id, config) in [
        (
            3,
            ServiceConfig {
                chat_model: String::new(),
                ..Default::default()
            },
        ),
        (
            5,
            ServiceConfig {
                chat_daily_limit: 0,
                ..Default::default()
            },
        ),
    ] {
        switch_on(&e, config).await?;
        e.handle(
            &click(id, OWNER, &format!("s:{CHAT}:aichat:enabled:false")),
            AT,
        )
        .await?;
        let effects = e.handle(&click(id + 1, OWNER, &on), AT).await?;
        assert!(texts(&effects).iter().any(|t| t == refusal), "{effects:?}");
        assert!(!enabled(&e).await?);
    }
    // At least one way to ask stays: @mention or the fortune.
    switch_on(&e, ServiceConfig::default()).await?;
    e.handle(&click(7, OWNER, &on), AT).await?;
    let refused = e
        .handle(&click(8, OWNER, &format!("f:{CHAT}:aichat:mention")), AT)
        .await
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "請至少保留一種觸發方式：@機器人或每日抽籤。"
    );
    let value: Value = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
    assert_eq!(value["mention"], true);
    e.handle(&click(9, OWNER, &format!("f:{CHAT}:aichat:fortune")), AT)
        .await?;
    e.handle(&click(10, OWNER, &format!("f:{CHAT}:aichat:mention")), AT)
        .await?;
    let value: Value = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
    assert_eq!(
        (&value["mention"], &value["fortune"]),
        (&json!(false), &json!(true))
    );
    Ok(())
}

#[tokio::test]
async fn an_at_mention_queues_one_answer_and_nothing_else_asks() -> Result<()> {
    let (e, _, _) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &json!({"enabled":true,"trigger":"all"}),
    )
    .await?;
    // @mentioning the bot asks; the question is the rest of the message.
    assert!(
        e.handle(&said(10, MEMBER, "@test_bot 你好"), AT)
            .await?
            .is_empty()
    );
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, format!("{}:aichat:{CHAT}:10", e.tenant));
    assert!(jobs[0].0.len() + ":final".len() <= 128);
    assert_eq!(jobs[0].1["question"], "你好");
    assert_eq!(
        turns(&e, CHAT, "user").await?[0],
        (10, MEMBER, 0, "你好".into())
    );
    // In any case and anywhere in the message.
    e.handle(&said(11, MEMBER, "请问 @TEST_BOT 在吗"), AT)
        .await?;
    assert_eq!(chat_jobs(&e).await?[1].1["question"], "请问  在吗");
    // Only the @mention: 「你好」, as the original bot.
    e.handle(&said(12, MEMBER, "@test_bot"), AT).await?;
    assert_eq!(chat_jobs(&e).await?[2].1["question"], "你好");
    // No card for the bot's own name.
    let cards: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:card:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(cards, 0);
    // Someone else's @name, words that once were triggers, and a reply to
    // something the bot said that is no AI answer on record do not ask (a
    // reply to an AI answer does since 10-04, see
    // `a_reply_to_the_ais_answer_goes_on_without_a_mention`).
    e.handle(&said(13, MEMBER, "@other_user 在吗"), AT).await?;
    e.handle(&said(14, MEMBER, "AI 你好"), AT).await?;
    let mut reply = message_at(15, MEMBER, "继续说", AT);
    reply["reply_to_message"] = json!({"message_id":50,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"上一个回答"});
    e.handle(&update(15, reply), AT).await?;
    assert_eq!(chat_jobs(&e).await?.len(), 3);
    // Replying with the @mention asks, with the replied message as a quote.
    let mut reply = message_at(16, MEMBER, "@test_bot 这是什么意思", AT);
    reply["reply_to_message"] = json!({"message_id":7,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":FRIEND,"first_name":"F"},"text":"天将降大任于斯人也"});
    e.handle(&update(16, reply.clone()), AT).await?;
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs.len(), 4);
    assert_eq!(jobs[3].1["quote"], "天将降大任于斯人也");
    // The same update again (redelivered) queues nothing more.
    e.handle(&update(16, reply), AT).await?;
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    assert_eq!(turns(&e, CHAT, "user").await?.len(), 4);
    // Switched off (the @mention), nothing asks.
    set(&e, json!({"mention":false,"fortune":true})).await?;
    e.handle(&said(17, MEMBER, "@test_bot 在吗"), AT).await?;
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    Ok(())
}

/// 10-04 (the 業主: 回覆 AI 助手的訊息就要觸發 AI 回覆，不用再 @ 一次機器人):
/// a reply to one of the AI's answers asks, whoever replies, with the answer
/// as the quote; a reply to anything else the bot said does not, nor does
/// any once the group turns `reply` off.
#[tokio::test]
async fn a_reply_to_the_ais_answer_goes_on_without_a_mention() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    let asks = |e: &Engine| {
        let e = e.clone();
        async move { Ok::<_, anyhow::Error>(chat_jobs(&e).await?.len()) }
    };
    // A message `from` sends in reply to message `to`, which `author` sent.
    let reply = |id: i64, from: i64, text: &str, to: i64, author: i64, said: &str| {
        let mut message = message_at(id, from, text, AT);
        message["reply_to_message"] = json!({"message_id":to,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},
            "from":{"id":author,"is_bot":author == BOT,"first_name":"X"},"text":said});
        update(id, message)
    };
    // The first question needs the @mention; its answer is message 50.
    brain.script([Ok("第一个回答".into())]);
    e.handle(&said(10, MEMBER, "@test_bot 第一个问题"), AT)
        .await?;
    run_all(&e, AT).await?;
    let answer = api.last_sent();
    assert_eq!(
        turns(&e, CHAT, "assistant").await?,
        [(answer, MEMBER, 10, "第一个回答".into())]
    );
    // Before the answer is on record nothing else the bot said counts: a
    // reply to its notice (no AI answer) asks nothing.
    e.handle(&reply(11, MEMBER, "为什么", 999, BOT, "⚠️ 请勿刷屏"), AT)
        .await?;
    // Nor does a reply to another member with no @mention.
    e.handle(&reply(12, MEMBER, "你说呢", 10, FRIEND, "随便聊聊"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 1);
    // A reply to the AI's answer, no @mention: asked, the answer quoted and
    // the member's round before along with it.
    assert!(
        e.handle(
            &reply(13, MEMBER, "那第二个呢", answer, BOT, "第一个回答"),
            AT
        )
        .await?
        .is_empty()
    );
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1].0, format!("{}:aichat:{CHAT}:13", e.tenant));
    assert_eq!(jobs[1].1["question"], "那第二个呢");
    assert_eq!(jobs[1].1["quote"], "第一个回答");
    let from = api.len();
    run_all(&e, AT).await?;
    let contents: Vec<String> = brain.last_turns().into_iter().map(|t| t.content).collect();
    assert_eq!(
        contents[1..],
        [
            "第一个问题".to_owned(),
            "第一个回答".into(),
            "（引用的消息：第一个回答）\n那第二个呢".into()
        ]
    );
    // The new answer replies to the reply, and can be replied to in turn.
    let sent = of(&api.since(from), "sendMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["reply_parameters"]["message_id"], 13);
    let second = api.last_sent();
    assert_ne!(second, answer);
    e.handle(&reply(14, MEMBER, "再多说一点", second, BOT, "x"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 3);
    // Whoever replies: another member goes on from the same answer.
    e.handle(
        &reply(15, FRIEND, "我也想知道", answer, BOT, "第一个回答"),
        AT,
    )
    .await?;
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs.len(), 4);
    assert_eq!(turns(&e, CHAT, "user").await?[3].1, FRIEND);
    // The same update again (redelivered) queues nothing more.
    e.handle(
        &reply(15, FRIEND, "我也想知道", answer, BOT, "第一个回答"),
        AT,
    )
    .await?;
    assert_eq!(asks(&e).await?, 4);
    // Never a bot's reply, an edit or a command.
    let mut bot = message_at(16, 777, "继续", AT);
    bot["from"]["is_bot"] = json!(true);
    bot["reply_to_message"] = json!({"message_id":answer,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"第一个回答"});
    e.handle(&update(16, bot), AT).await?;
    let mut edited = message_at(17, MEMBER, "继续", AT);
    edited["reply_to_message"] = json!({"message_id":answer,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"第一个回答"});
    let edited: Update = serde_json::from_value(json!({"update_id":17,"edited_message":edited}))?;
    e.handle(&edited, AT).await?;
    e.handle(&reply(18, MEMBER, "/id", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 4);
    // 僅管理員: a member's reply is not answered, an administrator's is.
    set(&e, json!({"who":"admins"})).await?;
    e.handle(&reply(19, MEMBER, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 4);
    e.handle(&reply(20, ADMIN, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 5);
    // Switched off in the group: a reply asks nothing; the @mention still does.
    set(&e, json!({"who":"all","reply":false})).await?;
    e.handle(&reply(21, MEMBER, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 5);
    e.handle(
        &reply(22, MEMBER, "@test_bot 继续", answer, BOT, "第一个回答"),
        AT,
    )
    .await?;
    assert_eq!(asks(&e).await?, 6);
    // A group that saved its settings before the switch existed has it on.
    e.db.put_settings(
        &e.scope(CHAT),
        aichat::MODULE,
        &json!({"enabled":true,"mention":true,"user_limit":20,"group_limit":60}),
    )
    .await?;
    let stored: aichat::Settings = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
    assert!(stored.reply);
    e.handle(&reply(23, MEMBER, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 7);
    // The @mention off, the fortune on: a reply still goes on from an answer.
    set(&e, json!({"mention":false,"fortune":true})).await?;
    e.handle(&reply(24, MEMBER, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 8);
    // An answer no longer on record (24 hours) is no AI answer any more.
    sqlx::query(
        &e.db
            .sql("DELETE FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='assistant'"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    e.handle(&reply(25, MEMBER, "继续", answer, BOT, "第一个回答"), AT)
        .await?;
    assert_eq!(asks(&e).await?, 8);
    Ok(())
}

#[tokio::test]
async fn bots_edits_forwards_commands_and_other_features_never_trigger() -> Result<()> {
    let (e, _, _) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    let asks = |e: &Engine| {
        let e = e.clone();
        async move { Ok::<_, anyhow::Error>(chat_jobs(&e).await?.len()) }
    };
    // A bot (channel identities and anonymous administrators post as one).
    let mut bot = message_at(1, 777, "@test_bot 在吗", AT);
    bot["from"]["is_bot"] = json!(true);
    e.handle(&update(1, bot), AT).await?;
    // An edit.
    let edited: Update = serde_json::from_value(
        json!({"update_id":2,"edited_message":message_at(2, MEMBER, "@test_bot 在吗", AT)}),
    )?;
    e.handle(&edited, AT).await?;
    // A forward, the linked channel's post, a message via a bot.
    for (id, key, value) in [
        (3, "forward_origin", json!({"type":"user","date":AT})),
        (4, "is_automatic_forward", json!(true)),
        (5, "via_bot", json!({"id":7,"is_bot":true,"first_name":"x"})),
    ] {
        let mut message = message_at(id, MEMBER, "@test_bot 在吗", AT);
        message[key] = value;
        e.handle(&update(id, message), AT).await?;
    }
    // A command, and a caption.
    e.handle(&said(6, MEMBER, "/start@test_bot"), AT).await?;
    let caption = json!({"message_id":7,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"M"},
        "photo":[{"file_id":"p","file_unique_id":"u","width":1,"height":1}],"caption":"@test_bot 这是什么","caption_entities":mentions("@test_bot 这是什么")});
    e.handle(&update(7, caption), AT).await?;
    assert_eq!(asks(&e).await?, 0);
    // A keyword reply answers instead.
    e.db.put_settings(
        &e.scope(CHAT),
        "keywords",
        &json!([{"id":"k","enabled":true,"keywords":["价格"],"exact":false,"case_sensitive":false,"content":{"text":"价格见置顶"}}]),
    )
    .await?;
    let effects = e.handle(&said(8, MEMBER, "@test_bot 价格多少"), AT).await?;
    assert_eq!(texts(&effects), ["价格见置顶"]);
    // The check-in word answers before the fortune word.
    set(&e, json!({"fortune":true})).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &json!({"enabled":true,"checkin_keyword":"抽签"}),
    )
    .await?;
    let effects = e.handle(&said(9, MEMBER, "抽签"), AT).await?;
    assert!(texts(&effects)[0].contains("签到"), "{effects:?}");
    // An administrator's 测 still tests the AI review.
    e.handle(&said(10, ADMIN, "测 @test_bot 你好"), AT).await?;
    let reviews: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='ai_review'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(reviews, 1);
    // A lookup answers first: an administrator's TRON address.
    e.db.put_settings(&e.scope(CHAT), "query", &json!({"tron_enabled":true}))
        .await?;
    e.handle(&said(11, ADMIN, &format!("@test_bot 查一下 {TRON}")), AT)
        .await?;
    let lookups: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='query'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(lookups, 1);
    assert_eq!(asks(&e).await?, 0);
    // Administrators only: a member is not answered, an administrator is.
    set(&e, json!({"who":"admins"})).await?;
    e.handle(&said(12, MEMBER, "@test_bot 在吗"), AT).await?;
    assert_eq!(asks(&e).await?, 0);
    e.handle(&said(13, ADMIN, "@test_bot 在吗"), AT).await?;
    assert_eq!(asks(&e).await?, 1);
    Ok(())
}

#[tokio::test]
async fn answers_reply_plainly_and_are_remembered_per_member() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    brain.script([Ok(
        "<think>先想一想</think>请看 https://example.com/x?a=1 和 t.me/abc 吧".into(),
    )]);
    e.handle(&said(10, MEMBER, "@test_bot 第一个问题"), AT)
        .await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let calls = api.since(from);
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(methods, ["sendChatAction", "sendMessage"]);
    assert_eq!(calls[0].1, json!({"chat_id":CHAT,"action":"typing"}));
    let answer = &calls[1].1;
    assert_eq!(answer["reply_parameters"]["message_id"], 10);
    assert_eq!(
        answer["reply_parameters"]["allow_sending_without_reply"],
        true
    );
    assert_eq!(answer["link_preview_options"]["is_disabled"], true);
    assert!(answer.get("parse_mode").is_none());
    assert_eq!(answer["text"], "请看 [链接已移除] 和 [链接已移除] 吧");
    // The system prompt: the neutral persona with the group's name, then
    // the rules; the question last.
    let asked = brain.last_turns();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].role, "system");
    assert!(asked[0].content.contains("测试群") && asked[0].content.contains("test_bot"));
    assert!(asked[0].content.contains("不超过 100 字"));
    assert!(!asked[0].content.contains("{dice}"), "no markers while off");
    assert_eq!(asked[1].content, "第一个问题");
    assert_eq!(
        turns(&e, CHAT, "assistant").await?,
        [(
            50,
            MEMBER,
            10,
            "请看 [链接已移除] 和 [链接已移除] 吧".into()
        )]
    );
    // The same member again: the round before comes along; another member
    // starts afresh.
    e.handle(&said(11, MEMBER, "@test_bot 第二个问题"), AT)
        .await?;
    run_all(&e, AT).await?;
    let contents: Vec<String> = brain.last_turns().into_iter().map(|t| t.content).collect();
    assert_eq!(
        contents[1..],
        [
            "第一个问题".to_owned(),
            "请看 [链接已移除] 和 [链接已移除] 吧".into(),
            "第二个问题".into()
        ]
    );
    e.handle(&said(12, FRIEND, "@test_bot 我是谁"), AT).await?;
    run_all(&e, AT).await?;
    assert_eq!(brain.last_turns().len(), 2);
    // Past context_minutes, or with no rounds kept, nothing comes along.
    let later = AT + 31 * 60;
    e.handle(
        &update(13, message_at(13, MEMBER, "@test_bot 第三个问题", later)),
        later,
    )
    .await?;
    run_all(&e, later).await?;
    assert_eq!(brain.last_turns().len(), 2);
    set(&e, json!({"context_turns":0})).await?;
    e.handle(&said(14, MEMBER, "@test_bot 第四个问题"), AT)
        .await?;
    run_all(&e, AT).await?;
    assert_eq!(brain.last_turns().len(), 2);
    // Over 2000 characters, the oldest round goes first.
    set(&e, json!({"context_turns":3})).await?;
    for (id, at, answer) in [(20, AT - 100, "甲"), (22, AT - 50, "乙")] {
        for (message, role, reply_to, content) in [
            (id, "user", 0, "问".repeat(200)),
            (id + 1, "assistant", id, answer.repeat(1000)),
        ] {
            sqlx::query(&e.db.sql("INSERT INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,?,?,?,?,?)"))
                .bind(&e.tenant).bind(CHAT).bind(message).bind(role).bind(THIRD).bind(reply_to).bind(content).bind(at)
                .execute(&e.db.pool).await?;
        }
    }
    e.handle(&said(30, THIRD, "@test_bot 还记得吗"), AT).await?;
    run_all(&e, AT).await?;
    let asked = brain.last_turns();
    assert_eq!(asked.len(), 4, "only the newer round fits");
    assert_eq!(asked[2].content, "乙".repeat(1000));
    Ok(())
}

#[tokio::test]
async fn rate_limits_explain_once_and_never_call_the_model() -> Result<()> {
    let (e, _, brain) = setup().await?;
    set(&e, json!({"user_limit":2,"group_limit":3,"user_daily":0})).await?;
    let ask = |id: i64, from: i64, at: i64| {
        let e = e.clone();
        async move {
            e.handle(
                &update(id, message_at(id, from, &format!("@test_bot 问题{id}"), at)),
                at,
            )
            .await
        }
    };
    assert!(ask(10, MEMBER, AT).await?.is_empty());
    assert!(ask(11, MEMBER, AT).await?.is_empty());
    // The third within a minute: said once (10 seconds), then nothing.
    let effects = ask(12, MEMBER, AT).await?;
    assert_eq!(texts(&effects), ["⏳ 问得太快了，每人每分钟最多问 2 次。"]);
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 10);
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 12);
    assert!(ask(13, MEMBER, AT).await?.is_empty());
    // Others go on until the group's limit.
    assert!(ask(14, FRIEND, AT).await?.is_empty());
    assert_eq!(
        texts(&ask(15, THIRD, AT).await?),
        ["⏳ 本群提问太多了，请稍等一分钟再问。"]
    );
    assert!(ask(16, FOURTH, AT).await?.is_empty());
    assert_eq!(chat_jobs(&e).await?.len(), 3);
    assert_eq!(turns(&e, CHAT, "user").await?.len(), 3);
    // A minute later the member may ask again.
    assert!(ask(17, MEMBER, AT + 60).await?.is_empty());
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    // Per member per 24 hours.
    set(&e, json!({"user_daily":3})).await?;
    assert_eq!(
        texts(&ask(18, MEMBER, AT + 120).await?),
        ["今天的 AI 提问次数用完了（每人 24 小时 3 次），明天再来吧。"]
    );
    // Across the bot: the owners' daily limit (4 questions so far).
    switch_on(
        &e,
        ServiceConfig {
            chat_daily_limit: 4,
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(
        texts(&ask(19, FRIEND, AT + 180).await?),
        ["今天 AI 助手的总额度用完了，明天再来吧。"]
    );
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    // Nothing blocked reached the model, and the owners see what was used.
    assert!(brain.asked().is_empty());
    assert_eq!(aichat::used(&e.db, &e.tenant, AT + 180).await?, 4);
    let page = e.handle(&update(40, json!({"message_id":40,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"O"},"text":"/ai"})), AT).await?;
    let text = texts(&page).join("\n");
    assert!(
        text.contains("聊天每日额度: 4 次／24 小时（0 为暂停） · 已用"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn long_questions_are_refused_before_any_ai_call() -> Result<()> {
    let (e, _, _) = setup().await?;
    let long = format!("@test_bot {}", "问".repeat(501));
    let effects = e.handle(&said(10, MEMBER, &long), AT).await?;
    assert_eq!(texts(&effects), ["问题太长了，请控制在 500 字以内。"]);
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 10);
    assert!(chat_jobs(&e).await?.is_empty());
    assert!(turns(&e, CHAT, "user").await?.is_empty());
    let fits = format!("@test_bot {}", "问".repeat(500));
    assert!(e.handle(&said(11, MEMBER, &fits), AT).await?.is_empty());
    assert_eq!(chat_jobs(&e).await?.len(), 1);
    // Said once a minute, as a limit is: long questions cannot make the bot
    // answer every message.
    assert!(e.handle(&said(12, MEMBER, &long), AT).await?.is_empty());
    let effects = e.handle(&said(13, MEMBER, &long), AT + 60).await?;
    assert_eq!(texts(&effects), ["问题太长了，请控制在 500 字以内。"]);
    assert_eq!(chat_jobs(&e).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn streaming_edits_the_placeholder_then_finishes_clean() -> Result<()> {
    let brain = Brain::new(5, Duration::from_millis(30));
    let (e, api) = setup_with(brain.clone(), true).await?;
    set(
        &e,
        json!({"stream":true,"interactions":true,"max_chars":300}),
    )
    .await?;
    let answer = "这是一个会慢慢写出来的回答，".repeat(8);
    brain.script([Ok(format!("{answer}{{dice}}"))]);
    e.handle(&said(10, MEMBER, "@test_bot 慢慢说"), AT).await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let calls = api.since(from);
    // The placeholder, replying to the question.
    assert_eq!(calls[0].0, "sendMessage");
    assert_eq!(calls[0].1["text"], "💭 思考中…");
    assert_eq!(calls[0].1["reply_parameters"]["message_id"], 10);
    let edits = of(&calls, "editMessageText");
    let (last, middle) = edits.split_last().unwrap();
    assert!(!middle.is_empty() && middle.len() <= 3, "{middle:?}");
    for edit in middle {
        assert_eq!(edit["message_id"], 50);
        let text = edit["text"].as_str().unwrap();
        assert!(text.ends_with('▌') && !text.contains('{'), "{text}");
    }
    // The last edit is the clean answer; the dice follows it.
    assert_eq!(last["text"], answer.trim());
    assert_eq!(calls.last().unwrap().0, "sendDice");
    assert_eq!(calls.last().unwrap().1["emoji"], "🎲");
    assert!(of(&calls, "sendChatAction").is_empty());
    // Streamed, the whole answer may take 45 seconds (ChatOptions::streaming).
    let (options, streamed) = brain.options.lock().unwrap()[0];
    assert!(streamed);
    assert_eq!(options.timeout, ai::STREAM_TIMEOUT);
    assert_eq!(options.first_token, ai::FIRST_TOKEN_TIMEOUT);
    assert_eq!(options.max_tokens, 600);
    assert_eq!(
        turns(&e, CHAT, "assistant").await?[0].0,
        50,
        "the placeholder is the answer"
    );
    // Only a marker: the dice replies to the question, the placeholder goes.
    brain.script([Ok("{dice}".into())]);
    e.handle(&said(12, THIRD, "@test_bot 丢个骰子"), AT).await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let calls = api.since(from);
    assert_eq!(calls[0].1["text"], "💭 思考中…");
    let dice = of(&calls, "sendDice");
    assert_eq!(dice[0]["reply_parameters"]["message_id"], 12);
    assert!(deletions(&e).await?.contains(&(api.last_sent() - 1, AT)));
    // A busy group (three answers this minute): typing and one reply.
    for id in 60..62 {
        sqlx::query(&e.db.sql("INSERT INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,'assistant',?,0,'x',?)"))
            .bind(&e.tenant).bind(CHAT).bind(id).bind(FRIEND).bind(AT - 10)
            .execute(&e.db.pool).await?;
    }
    e.handle(&said(11, FRIEND, "@test_bot 群里好忙"), AT)
        .await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let calls = api.since(from);
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(methods, ["sendChatAction", "sendMessage"]);
    let (options, streamed) = brain.options.lock().unwrap()[2];
    assert!(!streamed);
    assert_eq!(options.timeout, ai::CHAT_TIMEOUT);
    Ok(())
}

#[tokio::test]
async fn platform_rate_limit_stops_stream_edits_and_still_delivers() -> Result<()> {
    let brain = Brain::new(5, Duration::from_millis(30));
    let (e, api) = setup_with(brain.clone(), true).await?;
    set(&e, json!({"stream":true,"max_chars":300})).await?;
    api.limited.lock().unwrap().push(1);
    let answer = "限速的时候也要把回答送到，".repeat(8);
    brain.script([Ok(answer.clone())]);
    e.handle(&said(10, MEMBER, "@test_bot 说吧"), AT).await?;
    run_all(&e, AT).await?;
    // One edit, refused; no more edits after it.
    assert_eq!(of(&api.calls(), "editMessageText").len(), 1);
    // The last edit waits in the group's lane until the platform's 30 seconds.
    let job = format!("{}:aichat:{CHAT}:10:final", e.tenant);
    let (body, due): (String, i64) = sqlx::query_as(
        &e.db
            .sql("SELECT body,due_at FROM jobs WHERE tenant=? AND id=? AND kind='telegram'"),
    )
    .bind(&e.tenant)
    .bind(&job)
    .fetch_one(&e.db.pool)
    .await?;
    let edit: Effect = serde_json::from_str(&body)?;
    assert_eq!(edit.method, "editMessageText");
    assert_eq!(edit.body["message_id"], 50);
    assert_eq!(edit.body["text"], answer.trim());
    assert_eq!(due, AT + 30);
    assert_eq!(turns(&e, CHAT, "assistant").await?.len(), 1);
    // The group cools down: the next answer is not streamed.
    e.handle(&said(11, FRIEND, "@test_bot 还在吗"), AT).await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let methods: Vec<String> = api.since(from).into_iter().map(|(m, _)| m).collect();
    assert_eq!(methods, ["sendChatAction", "sendMessage"]);
    // Once due, the lane sends it.
    run_all(&e, AT + 30).await?;
    assert_eq!(
        of(&api.calls(), "editMessageText").last().unwrap()["text"],
        answer.trim()
    );
    Ok(())
}

#[tokio::test]
async fn model_failures_are_explained_in_the_group() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    for (id, error, text) in [
        (10, AiError::Timeout, "⏳ AI 响应超时，请稍后再问。"),
        (11, AiError::Busy, "⏳ AI 服务繁忙，请稍后再问。"),
        (
            12,
            AiError::Refused(401),
            "❌ AI 服务拒绝了请求（密钥或模型可能有误），请通知业主在 /ai 检查。",
        ),
        (13, AiError::Empty, "🤔 AI 没有给出回答，换个问法试试。"),
        (14, AiError::Network, "❌ 暂时连不上 AI 服务，请稍后再问。"),
    ] {
        brain.script([Err(error)]);
        let from = api.len();
        e.handle(&said(id, MEMBER, &format!("@test_bot 问题{id}")), AT)
            .await?;
        run_all(&e, AT).await?;
        let sent = of(&api.since(from), "sendMessage");
        assert_eq!(sent.len(), 1, "{error}");
        assert_eq!(sent[0]["text"], text);
        assert_eq!(sent[0]["reply_parameters"]["message_id"], id);
        // Gone after 15 seconds.
        assert!(
            deletions(&e).await?.contains(&(api.last_sent(), AT + 15)),
            "{error}"
        );
    }
    // Only markers and nothing to send them with: no answer either.
    brain.script([Ok("{dice}".into())]);
    let from = api.len();
    e.handle(&said(15, MEMBER, "@test_bot 掷个骰子"), AT)
        .await?;
    run_all(&e, AT).await?;
    assert_eq!(
        of(&api.since(from), "sendMessage")[0]["text"],
        "🤔 AI 没有给出回答，换个问法试试。"
    );
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    // A sticker marker alone while the library is empty, or a dice the
    // platform refuses: no answer either, and said so.
    set(&e, json!({"interactions":true,"stickers":[]})).await?;
    brain.script([Ok("{tz:👍}".into())]);
    let from = api.len();
    e.handle(&said(20, MEMBER, "@test_bot 发个贴纸"), AT)
        .await?;
    run_all(&e, AT).await?;
    let calls = api.since(from);
    assert!(of(&calls, "sendSticker").is_empty());
    assert_eq!(
        of(&calls, "sendMessage")[0]["text"],
        "🤔 AI 没有给出回答，换个问法试试。"
    );
    // Nothing in the library: the model is not told of stickers.
    let system = &brain.last_turns()[0].content;
    assert!(
        system.contains("{dice}") && !system.contains("{tz:"),
        "{system}"
    );
    api.refused.lock().unwrap().push("sendDice");
    brain.script([Ok("{dice}".into())]);
    let from = api.len();
    e.handle(&said(21, MEMBER, "@test_bot 掷骰子"), AT).await?;
    run_all(&e, AT).await?;
    let calls = api.since(from);
    assert_eq!(of(&calls, "sendDice").len(), 1);
    let sent = of(&calls, "sendMessage");
    assert_eq!(sent[0]["text"], "🤔 AI 没有给出回答，换个问法试试。");
    assert_eq!(sent[0]["reply_parameters"]["message_id"], 21);
    assert!(deletions(&e).await?.contains(&(api.last_sent(), AT + 15)));
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    api.refused.lock().unwrap().clear();
    set(&e, json!({"interactions":false})).await?;
    // Streaming: the placeholder becomes the explanation.
    set(&e, json!({"stream":true})).await?;
    brain.script([Err(AiError::Timeout)]);
    let from = api.len();
    e.handle(&said(16, MEMBER, "@test_bot 串流失败"), AT)
        .await?;
    run_all(&e, AT).await?;
    let calls = api.since(from);
    assert_eq!(of(&calls, "sendMessage")[0]["text"], "💭 思考中…");
    let edit = of(&calls, "editMessageText").pop().unwrap();
    assert_eq!(edit["text"], "⏳ AI 响应超时，请稍后再问。");
    let placeholder = edit["message_id"].as_i64().unwrap();
    assert!(deletions(&e).await?.contains(&(placeholder, AT + 15)));
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn stickers_and_dice_follow_the_markers_and_the_switch() -> Result<()> {
    let (e, api, brain) = setup().await?;
    let library = json!([
        {"file_id":"F1","unique_id":"U1","emoji":"👍"},
        {"file_id":"F2","unique_id":"U2","emoji":"😀"},
    ]);
    set(
        &e,
        json!({"interactions":true,"stickers":library,"user_limit":20,"group_limit":60}),
    )
    .await?;
    let mut id = 10;
    let mut answer = |reply: &str| {
        id += 1;
        brain.script([Ok(reply.to_owned())]);
        let (e, api, id) = (e.clone(), api.clone(), id);
        async move {
            let from = api.len();
            e.handle(&said(id, MEMBER, &format!("@test_bot 第{id}问")), AT)
                .await?;
            run_all(&e, AT).await?;
            Ok::<_, anyhow::Error>(
                api.since(from)
                    .into_iter()
                    .filter(|(m, _)| m != "sendChatAction" && !m.starts_with("get"))
                    .collect::<Vec<_>>(),
            )
        }
    };
    // Text first, then the dice.
    let calls = answer("好呀{dice}").await?;
    assert_eq!(calls[0].0, "sendMessage");
    assert_eq!(calls[0].1["text"], "好呀");
    assert_eq!(
        (calls[1].0.as_str(), &calls[1].1["emoji"]),
        ("sendDice", &json!("🎲"))
    );
    // A marker alone: the dart, replying to the question.
    let calls = answer("{dart}").await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].0.as_str(), &calls[0].1["emoji"]),
        ("sendDice", &json!("🎯"))
    );
    assert_eq!(calls[0].1["reply_parameters"]["message_id"], 12);
    // The sticker with that emoji, else any.
    let calls = answer("{tz:👍}看这个").await?;
    assert_eq!(calls[0].1["text"], "看这个");
    assert_eq!(
        (calls[1].0.as_str(), &calls[1].1["sticker"]),
        ("sendSticker", &json!("F1"))
    );
    let calls = answer("喵{tz:🐱}").await?;
    assert_eq!(calls[1].0, "sendSticker");
    assert!(["F1", "F2"].contains(&calls[1].1["sticker"].as_str().unwrap()));
    // Two markers: only the first; aliases work.
    let calls = answer("好{dc}{dice}").await?;
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["emoji"], "🎯");
    // An empty library sends no sticker.
    set(&e, json!({"stickers":[]})).await?;
    let calls = answer("{tz:👍}好").await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["text"], "好");
    // Switched off: the marker goes, nothing is sent for it.
    set(&e, json!({"interactions":false})).await?;
    let calls = answer("好呀{dice}").await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["text"], "好呀");
    // The markers are explained to the model only while switched on.
    assert!(!brain.last_turns()[0].content.contains("{dice}"));
    let asked = brain.asked();
    assert!(asked[0][0].content.contains("{tz:表情}"));
    // The clean-up itself.
    let (text, first) = aichat::clean("{FOOT}球{bowling}", "zh-CN", 100);
    assert_eq!(
        (text.as_str(), first),
        ("球", Some(aichat::Interaction::Dice("⚽")))
    );
    let (text, first) = aichat::clean("x{dice:slot}", "zh-CN", 100);
    assert_eq!(
        (text.as_str(), first),
        ("x", Some(aichat::Interaction::Dice("🎰")))
    );
    let (text, _) = aichat::clean(&"长".repeat(20), "zh-CN", 10);
    assert_eq!(text, format!("{}…", "长".repeat(10)));
    // Whatever the platform would link goes: bare domains (with a path),
    // @usernames and tg:// too; numbers and abbreviations stay.
    let (text, _) = aichat::clean(
        "欢迎来spam.com/x找@ad_seller，或 tg://resolve?domain=ad 和 AD.Example.org",
        "zh-CN",
        200,
    );
    assert_eq!(
        text,
        "欢迎来[链接已移除]找[链接已移除]，或 [链接已移除] 和 [链接已移除]"
    );
    let plain = "版本 3.14，约 1.5 元，e.g. 这样，@ab 也行";
    assert_eq!(aichat::clean(plain, "zh-CN", 200).0, plain);
    Ok(())
}

#[tokio::test]
async fn sticker_library_takes_stickers_in_private_and_guards_revisions() -> Result<()> {
    let (e, api, _) = setup().await?;
    let stickers = |e: &Engine| {
        let e = e.clone();
        async move {
            let value: aichat::Settings = e.db.settings(&e.scope(CHAT), aichat::MODULE).await?;
            Ok::<_, anyhow::Error>(value.stickers)
        }
    };
    let sticker = |id: i64, unique: &str, emoji: Option<&str>| {
        let mut body = json!({"file_id":format!("file-{id}"),"file_unique_id":unique});
        if let Some(emoji) = emoji {
            body["emoji"] = json!(emoji);
        }
        private(id, OWNER, json!({"sticker":body}))
    };
    let opened = e
        .handle(&click(1, OWNER, &format!("aic:{CHAT}:stk")), AT)
        .await?;
    let shown = page(&opened, &api);
    assert!(shown.body["text"].as_str().unwrap().contains("当前 0 张"));
    assert!(callbacks(&shown).contains(&format!("aic:{CHAT}:stkadd")));
    // Adding: stickers sent in the private chat are kept, the input removed,
    // the page drawn again, and it keeps waiting.
    e.handle(&click(2, OWNER, &format!("aic:{CHAT}:stkadd")), AT)
        .await?;
    let effects = e.handle(&sticker(3, "U1", Some("👍")), AT).await?;
    assert!(
        effects
            .iter()
            .any(|e| e.method == "deleteMessage" && e.body["message_id"] == 3)
    );
    let redrawn = page(&effects, &api);
    assert_eq!(redrawn.method, "editMessageText");
    assert!(redrawn.body["text"].as_str().unwrap().contains("当前 1 张"));
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_some()
    );
    // The same sticker again is kept once; one without an emoji gets ❓.
    e.handle(&sticker(4, "U1", Some("👍")), AT).await?;
    e.handle(&sticker(5, "U2", None), AT).await?;
    let kept = stickers(&e).await?;
    assert_eq!(
        kept.iter().map(|s| s.emoji.as_str()).collect::<Vec<_>>(),
        ["👍", "❓"]
    );
    assert_eq!(kept[0].file_id, "file-3");
    // Text is not a sticker.
    let refused = e
        .handle(&private(6, OWNER, json!({"text":"hello"})), AT)
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "請傳送貼圖。");
    assert_eq!(
        gouer::bot::editor::error_text(&refused, "zh-CN").unwrap(),
        "请发送贴纸。"
    );
    // Thirty at most.
    let full: Vec<Value> = (0..30)
        .map(|i| json!({"file_id":format!("f{i}"),"unique_id":format!("u{i}"),"emoji":"😀"}))
        .collect();
    set(&e, json!({"stickers":full})).await?;
    let refused = e
        .handle(&sticker(7, "U-new", Some("😀")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "貼圖庫最多 30 張。");
    assert_eq!(stickers(&e).await?.len(), 30);
    // ✅ Done ends the waiting.
    e.handle(&click(8, OWNER, &format!("aic:{CHAT}:stk")), AT)
        .await?;
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_none()
    );
    // A delete from a page drawn before a change is refused; from the
    // current page it works.
    let (_, old): (Value, i64) =
        e.db.settings_snapshot(&e.scope(CHAT), aichat::MODULE)
            .await?;
    set(&e, json!({"stream":true})).await?;
    let refused = e
        .handle(&click(9, OWNER, &format!("aic:{CHAT}:stkdel:{old}:0")), AT)
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "貼圖庫已更新，請重新開啟。");
    assert_eq!(stickers(&e).await?.len(), 30);
    let (_, current): (Value, i64) =
        e.db.settings_snapshot(&e.scope(CHAT), aichat::MODULE)
            .await?;
    let effects = e
        .handle(
            &click(10, OWNER, &format!("aic:{CHAT}:stkdel:{current}:0")),
            AT,
        )
        .await?;
    assert_eq!(stickers(&e).await?.len(), 29);
    assert_eq!(stickers(&e).await?[0].unique_id, "u1");
    for data in callbacks(&page(&effects, &api)) {
        assert!(data.len() <= 64, "{data}");
    }
    // Members cannot open it.
    assert!(
        e.handle(&click(11, MEMBER, &format!("aic:{CHAT}:stk")), AT)
            .await
            .is_err()
    );
    // Clearing asks first.
    let (_, current): (Value, i64) =
        e.db.settings_snapshot(&e.scope(CHAT), aichat::MODULE)
            .await?;
    let confirm = e
        .handle(
            &click(12, OWNER, &format!("aic:{CHAT}:stkclr:{current}")),
            AT,
        )
        .await?;
    assert!(callbacks(&page(&confirm, &api)).contains(&format!("aic:{CHAT}:stkclryes:{current}")));
    assert_eq!(stickers(&e).await?.len(), 29);
    let cleared = e
        .handle(
            &click(13, OWNER, &format!("aic:{CHAT}:stkclryes:{current}")),
            AT,
        )
        .await?;
    assert!(stickers(&e).await?.is_empty());
    assert!(
        page(&cleared, &api).body["text"]
            .as_str()
            .unwrap()
            .starts_with("✅ 贴纸库已清空。")
    );
    let audits: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='aichat_sticker'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audits, 4);
    Ok(())
}

#[tokio::test]
async fn daily_fortune_once_per_member_per_day() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"fortune":true})).await?;
    // A message edited into /cq draws nothing (edits never ask).
    let mut edited = message_at(9, MEMBER, "/cq", AT);
    edited["edit_date"] = json!(AT + 5);
    let edited: Update = serde_json::from_value(json!({"update_id":9,"edited_message":edited}))?;
    assert!(e.handle(&edited, AT + 5).await?.is_empty());
    assert!(chat_jobs(&e).await?.is_empty());
    let verse = r#"{"poem":["一帆风顺好行船","春风得意马蹄轻","贵人相助事业成","福星高照喜盈门"],"reading":"近期运势不错，<保持>努力。"}"#;
    brain.script([Ok(verse.into())]);
    assert!(e.handle(&said(10, MEMBER, "抽签"), AT).await?.is_empty());
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs[0].0, format!("{}:fortune:{CHAT}:10", e.tenant));
    run_all(&e, AT).await?;
    let told = of(&api.calls(), "sendMessage").pop().unwrap();
    let text = told["text"].as_str().unwrap();
    assert_eq!(told["parse_mode"], "HTML");
    assert_eq!(told["reply_parameters"]["message_id"], 10);
    assert!(
        text.starts_with("🎐 <a href=\"tg://user?id=42\">Mem</a> 抽到了「"),
        "{text}"
    );
    assert!(
        text.contains("签诗：\n一帆风顺好行船\n春风得意马蹄轻"),
        "{text}"
    );
    assert!(
        text.contains("解签：近期运势不错，&lt;保持&gt;努力。"),
        "{text}"
    );
    // The model only writes the verse for the grade drawn here.
    let asked = brain.last_turns();
    assert!(asked[0].content.contains("解签师") && asked[1].content.starts_with("签等："));
    let (grade,): (String,) = sqlx::query_as(
        &e.db
            .sql("SELECT body FROM ai_fortunes WHERE tenant=? AND user_id=? AND state='done'"),
    )
    .bind(&e.tenant)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    let grade = serde_json::from_str::<Value>(&grade)?["grade"]
        .as_i64()
        .unwrap();
    let name = ["上上签", "上吉签", "中吉签", "中平签", "下签"][grade as usize - 1];
    assert!(text.contains(&format!("抽到了「{name}」")), "{text}");
    // Once a day: the same member again (any case, or /cq) is told, and the
    // word goes with the reply after 10 seconds (a command at once).
    let again = format!("今天已经抽过签了（{name}），明天再来吧～");
    let effects = e.handle(&said(11, MEMBER, "C Q"), AT).await?;
    assert_eq!(texts(&effects), std::slice::from_ref(&again));
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 10);
    assert!(deletions(&e).await?.contains(&(11, AT + 10)));
    // Said once a minute (as a limit is); the word still goes.
    let soon = AT + 1;
    assert!(
        e.handle(&update(19, message_at(19, MEMBER, "抽签", soon)), soon)
            .await?
            .is_empty()
    );
    assert!(deletions(&e).await?.contains(&(19, soon + 10)));
    let later = AT + 61;
    let effects = e
        .handle(&update(12, message_at(12, MEMBER, "/cq", later)), later)
        .await?;
    assert_eq!(texts(&effects), std::slice::from_ref(&again));
    assert!(
        effects
            .iter()
            .any(|e| e.method == "deleteMessage" && e.body["message_id"] == 12)
    );
    // A command said nothing to within the minute goes at once all the same.
    assert!(
        e.handle(
            &update(20, message_at(20, MEMBER, "/cq", later + 1)),
            later + 1
        )
        .await?
        .is_empty()
    );
    assert!(deletions(&e).await?.contains(&(20, later + 1)));
    assert_eq!(chat_jobs(&e).await?.len(), 1);
    // The next day, again.
    let tomorrow = AT + 86_400;
    e.handle(
        &update(13, message_at(13, MEMBER, "抽签", tomorrow)),
        tomorrow,
    )
    .await?;
    assert_eq!(chat_jobs(&e).await?.len(), 2);
    // Nothing usable from the model: the tube is empty, the day not counted.
    brain.script([Err(AiError::Timeout)]);
    e.handle(&said(14, FRIEND, "/抽签"), AT).await?;
    let from = api.len();
    run_all(&e, AT).await?;
    let sent = of(&api.since(from), "sendMessage");
    assert_eq!(sent[0]["text"], "签筒暂时空了，过会儿再试试～");
    assert!(deletions(&e).await?.contains(&(api.last_sent(), AT + 15)));
    let rows: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM ai_fortunes WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(FRIEND)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(rows, 0);
    e.handle(&said(15, FRIEND, "抽簽"), AT).await?;
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    // A draw in progress holds the day: the same member is not answered.
    assert!(e.handle(&said(16, FRIEND, "抽签"), AT).await?.is_empty());
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    // Switched off: the word is just chat.
    set(&e, json!({"fortune":false})).await?;
    assert!(e.handle(&said(17, THIRD, "抽签"), AT).await?.is_empty());
    assert!(e.handle(&said(18, THIRD, "/cq"), AT).await?.is_empty());
    assert_eq!(chat_jobs(&e).await?.len(), 4);
    Ok(())
}

#[tokio::test]
async fn a_newcomer_under_ai_review_is_answered_only_if_not_removed() -> Result<()> {
    let (e, api, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    // An ad: the answer waits for the review, which removes the message.
    e.handle(&said(10, MEMBER, "@test_bot 买广告找我"), AT)
        .await?;
    let jobs = chat_jobs(&e).await?;
    assert_eq!(jobs[0].2, format!("{}:ai:{CHAT}:10", e.tenant));
    run_all(&e, AT).await?;
    let calls = api.calls();
    assert!(
        calls
            .iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 10)
    );
    assert!(of(&calls, "sendChatAction").is_empty());
    assert!(
        !of(&calls, "sendMessage")
            .iter()
            .any(|b| b["reply_parameters"]["message_id"] == 10)
    );
    let (state, note): (String, String) = sqlx::query_as(
        &e.db
            .sql("SELECT state,last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(&jobs[0].0)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(
        (state.as_str(), note.as_str()),
        ("done", "removed by ai review")
    );
    // Not an ad: answered once the review passes.
    e.handle(&said(11, FRIEND, "@test_bot 今天天气怎样"), AT)
        .await?;
    run_all(&e, AT).await?;
    assert!(
        of(&api.calls(), "sendMessage")
            .iter()
            .any(|b| b["reply_parameters"]["message_id"] == 11)
    );
    Ok(())
}

#[tokio::test]
async fn interrupted_or_switched_off_work_sends_nothing() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"fortune":true})).await?;
    // Cut short before: done without a word, a fortune's day released.
    e.handle(&said(10, MEMBER, "@test_bot 在吗"), AT).await?;
    e.handle(&said(11, FRIEND, "抽签"), AT).await?;
    while let Some(mut job) = e.db.claim_job(&e.tenant, AT).await? {
        job.attempts = 2;
        runtime::execute_job_at(&e, &job, AT).await?;
    }
    let spoke = |api: &Api| api.calls().iter().any(|(m, _)| !m.starts_with("get"));
    assert!(!spoke(&api), "{:?}", api.calls());
    assert!(brain.asked().is_empty());
    let fortunes: i64 =
        sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM ai_fortunes WHERE tenant=?"))
            .bind(&e.tenant)
            .fetch_one(&e.db.pool)
            .await?;
    assert_eq!(fortunes, 0);
    // Queued, then the owners switch AI off: nothing.
    e.handle(&said(12, MEMBER, "@test_bot 还在吗"), AT).await?;
    e.db.put_settings(
        &ai::service_scope(&e.tenant),
        ai::SERVICE,
        &ServiceConfig {
            enabled: false,
            ..Default::default()
        },
    )
    .await?;
    run_all(&e, AT).await?;
    // Queued, then the group switches it off: nothing.
    switch_on(&e, ServiceConfig::default()).await?;
    e.handle(&said(13, THIRD, "@test_bot 你好"), AT).await?;
    set(&e, json!({"enabled":false})).await?;
    run_all(&e, AT).await?;
    assert!(!spoke(&api), "{:?}", api.calls());
    assert!(brain.asked().is_empty());
    let notes: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT last_error FROM jobs WHERE tenant=? AND kind='ai_chat' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(
        notes,
        [
            "interrupted; not answered again",
            "assistant off",
            "assistant off",
            "interrupted; not answered again"
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_switched_off_service_is_silent_to_members_and_explained_to_admins() -> Result<()> {
    let brain = Brain::new(1, Duration::ZERO);
    let (e, _) = setup_with(brain, false).await?;
    assert!(
        e.handle(&said(10, MEMBER, "@test_bot 在吗"), AT)
            .await?
            .is_empty()
    );
    let effects = e.handle(&said(11, ADMIN, "@test_bot 在吗"), AT).await?;
    assert_eq!(
        texts(&effects),
        [
            "AI 功能尚未开启：业主要先在私聊发 /ai 填入 API（服务地址与密钥）、设置聊天模型并开启总开关。"
        ]
    );
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
    // Said once a minute.
    assert!(
        e.handle(&said(12, ADMIN, "@test_bot 在吗"), AT)
            .await?
            .is_empty()
    );
    // Filled in but without a chat model: the same.
    switch_on(
        &e,
        ServiceConfig {
            chat_model: String::new(),
            ..Default::default()
        },
    )
    .await?;
    assert!(
        e.handle(&said(13, MEMBER, "@test_bot 在吗"), AT)
            .await?
            .is_empty()
    );
    assert!(chat_jobs(&e).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_page_shows_state_model_triggers_and_limits_in_three_languages() -> Result<()> {
    let brain = Brain::new(1, Duration::ZERO);
    let (e, api) = setup_with(brain, false).await?;
    let module = settings::module(aichat::MODULE)?;
    for (id, language, parts) in [
        (
            1,
            "zh-TW",
            [
                "AI 助手",
                "聊天模型: big-pickle",
                "@機器人時回答: ✅",
                "每人每分鐘 3 次 · 全群每分鐘 8 次 · 每人每天 20 次",
                "/ai",
            ],
        ),
        (
            2,
            "zh-CN",
            [
                "AI 助手",
                "聊天模型: big-pickle",
                "@机器人时回答: ✅",
                "每人每分钟 3 次 · 全群每分钟 8 次 · 每人每天 20 次",
                "/ai",
            ],
        ),
        (
            3,
            "en",
            [
                "AI assistant",
                "Chat model: big-pickle",
                "Answer when @mentioned: ✅",
                "3 a minute each · 8 a minute in all · 20 a day each",
                "/ai",
            ],
        ),
    ] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
            .await?;
        let main = page(
            &e.handle(&click(id * 10, OWNER, &format!("m:{CHAT}:aichat")), AT)
                .await?,
            &api,
        );
        let more = page(
            &e.handle(
                &click(id * 10 + 1, OWNER, &format!("m:{CHAT}:aichat:more")),
                AT,
            )
            .await?,
            &api,
        );
        let text = main.body["text"].as_str().unwrap();
        for part in parts {
            assert!(text.contains(part), "{language}: {part}: {text}");
        }
        for shown in [&main, &more] {
            assert!(!shown.body.to_string().contains('…'), "{language}");
        }
        let mut controls = callbacks(&main);
        controls.extend(callbacks(&more));
        assert!(controls.iter().all(|c| c.len() <= 64), "{controls:?}");
        assert!(controls.contains(&format!("aic:{CHAT}:stk")));
        assert!(controls.contains(&format!("aic:{CHAT}:forget")));
        // No trigger words; 回覆 AI 接著問 has its switch since 10-04.
        assert!(!controls.iter().any(|c| c.contains("triggers")));
        assert!(controls.contains(&format!("f:{CHAT}:aichat:reply")));
        for field in &module.fields {
            let target = format!(":{CHAT}:aichat:{}", field.key);
            assert!(
                controls
                    .iter()
                    .any(|c| matches!(c.as_bytes().first(), Some(b'f' | b's' | b'p'))
                        && (c[1..] == target || c[1..].starts_with(&format!("{target}:")))),
                "{language}: {} has no control",
                field.key
            );
        }
    }
    // Ready: the owners' part is not explained any more.
    switch_on(&e, ServiceConfig::default()).await?;
    let main = page(
        &e.handle(&click(40, OWNER, &format!("m:{CHAT}:aichat")), AT)
            .await?,
        &api,
    );
    let text = main.body["text"].as_str().unwrap();
    assert!(
        text.contains("AI assistant") && !text.contains("/ai"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn forget_clears_this_group_only() -> Result<()> {
    let (e, api, _) = setup().await?;
    for chat in [CHAT, OTHER] {
        for (message, role, reply_to) in [(10, "user", 0), (50, "assistant", 10)] {
            sqlx::query(&e.db.sql("INSERT INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,?,?,?,'秘密',?)"))
                .bind(&e.tenant).bind(chat).bind(message).bind(role).bind(MEMBER).bind(reply_to).bind(AT)
                .execute(&e.db.pool).await?;
        }
    }
    let confirm = e
        .handle(&click(1, OWNER, &format!("aic:{CHAT}:forget")), AT)
        .await?;
    assert!(callbacks(&page(&confirm, &api)).contains(&format!("aic:{CHAT}:forgetyes")));
    assert_eq!(turns(&e, CHAT, "assistant").await?.len(), 1);
    let done = e
        .handle(&click(2, OWNER, &format!("aic:{CHAT}:forgetyes")), AT)
        .await?;
    let shown = page(&done, &api);
    assert!(
        shown.body["text"]
            .as_str()
            .unwrap()
            .starts_with("✅ 已清空本群的 AI 对话记忆。")
    );
    assert!(callbacks(&shown).contains(&format!("aic:{CHAT}:forget")));
    // This group's words are gone; its questions still count.
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    assert_eq!(
        turns(&e, CHAT, "user").await?,
        [(10, MEMBER, 0, String::new())]
    );
    assert_eq!(aichat::used(&e.db, &e.tenant, AT).await?, 2);
    // The other group keeps its own.
    assert_eq!(turns(&e, OTHER, "assistant").await?[0].3, "秘密");
    assert_eq!(turns(&e, OTHER, "user").await?[0].3, "秘密");
    let audit: (i64, String) = sqlx::query_as(
        &e.db
            .sql("SELECT user_id,body FROM audit_log WHERE tenant=? AND action='aichat_forget'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audit.0, OWNER);
    assert_eq!(serde_json::from_str::<Value>(&audit.1)?["answers"], 1);
    // Members cannot.
    assert!(
        e.handle(&click(3, MEMBER, &format!("aic:{CHAT}:forgetyes")), AT)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn what_an_answer_schedules_counts_from_when_it_is_sent() -> Result<()> {
    // Run for real: the model takes two seconds, so the job's start and the
    // time the group is told differ.
    const WAIT: Duration = Duration::from_millis(2_100);
    let brain = Brain::new(5, Duration::from_millis(30));
    let (e, api) = setup_with(brain.clone(), true).await?;
    set(
        &e,
        json!({"user_limit":20,"group_limit":60,"delete_after":60,"max_chars":300}),
    )
    .await?;
    *brain.delay.lock().unwrap() = WAIT;
    let start = gouer::db::now();
    let ask = |id: i64, text: &str| update(id, message_at(id, MEMBER, text, start));
    // A model timing out after its wait: the explanation still stays its
    // 15 seconds.
    brain.script([Err(AiError::Timeout)]);
    e.handle(&ask(10, "@test_bot 慢慢想"), start).await?;
    run_now(&e).await?;
    assert_eq!(
        of(&api.calls(), "sendMessage").last().unwrap()["text"],
        "⏳ AI 响应超时，请稍后再问。"
    );
    let due = deletion_of(&e, api.last_sent()).await?;
    assert!(due >= start + 2 + 15, "due {due}, started {start}");
    // An answer after the wait: kept its 60 seconds, recorded when sent.
    e.handle(&ask(11, "@test_bot 再想想"), start).await?;
    run_now(&e).await?;
    let answered = api.last_sent();
    let due = deletion_of(&e, answered).await?;
    assert!(due >= start + 2 + 60, "due {due}, started {start}");
    let (at,): (i64,) = sqlx::query_as(&e.db.sql(
        "SELECT at FROM ai_chat_turns WHERE tenant=? AND chat_id=? AND role='assistant' AND message_id=?",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(answered)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(at >= start + 2, "recorded {at}, started {start}");
    // The platform's rate limit met while streaming: the group cools down
    // from then, and the last edit waits that long.
    set(&e, json!({"stream":true})).await?;
    api.limited.lock().unwrap().push(1);
    brain.script([Ok("限速的时候也要把回答送到，".repeat(8))]);
    e.handle(&ask(12, "@test_bot 说吧"), start).await?;
    run_now(&e).await?;
    assert_eq!(of(&api.calls(), "editMessageText").len(), 1);
    let (_, due) = final_edit(&e, 12).await?;
    assert!(due >= start + 2 + 30, "due {due}, started {start}");
    Ok(())
}

#[tokio::test]
async fn a_placeholder_never_stays_behind() -> Result<()> {
    let brain = Brain::new(5, Duration::from_millis(30));
    let (e, api) = setup_with(brain.clone(), true).await?;
    set(
        &e,
        json!({"stream":true,"max_chars":300,"user_limit":20,"group_limit":60}),
    )
    .await?;
    // Rate limited mid-stream, then the model fails: no edit while the group
    // cools down; the explanation waits in the group's lane and the
    // placeholder goes 15 seconds after it shows.
    api.limited.lock().unwrap().push(1);
    brain.script([Ok("先写一半的回答，然后就出错了。".repeat(6))]);
    *brain.fail_after.lock().unwrap() = Some(AiError::Timeout);
    e.handle(&said(10, MEMBER, "@test_bot 说到一半"), AT)
        .await?;
    run_all(&e, AT).await?;
    let placeholder = 50;
    assert_eq!(of(&api.calls(), "editMessageText").len(), 1);
    let (edit, due) = final_edit(&e, 10).await?;
    assert_eq!(edit.method, "editMessageText");
    assert_eq!(edit.body["message_id"], placeholder);
    assert_eq!(edit.body["text"], "⏳ AI 响应超时，请稍后再问。");
    assert_eq!(due, AT + 30);
    assert_eq!(deletion_of(&e, placeholder).await?, AT + 45);
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    // After the cool-down: the platform refuses the explanation's edit, or
    // the answer's last edit; the placeholder goes at once either way.
    api.refused.lock().unwrap().push("final");
    let later = AT + 31;
    brain.script([Err(AiError::Network)]);
    e.handle(
        &update(11, message_at(11, MEMBER, "@test_bot 连不上", later)),
        later,
    )
    .await?;
    run_all(&e, later).await?;
    let placeholder = api.last_sent();
    assert_eq!(deletion_of(&e, placeholder).await?, later);
    brain.script([Ok("这个回答最后一次改写会被拒绝。".repeat(6))]);
    e.handle(
        &update(12, message_at(12, FRIEND, "@test_bot 再来", later)),
        later,
    )
    .await?;
    run_all(&e, later).await?;
    let placeholder = api.last_sent();
    assert_eq!(
        of(&api.calls(), "sendMessage").last().unwrap()["text"],
        "💭 思考中…"
    );
    assert_eq!(deletion_of(&e, placeholder).await?, later);
    let note: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:aichat:{CHAT}:12", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(note, "answer not delivered");
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_fortune_is_told_once_however_draws_overlap() -> Result<()> {
    let (e, api, brain) = setup().await?;
    set(&e, json!({"fortune":true})).await?;
    e.db.put_settings(
        &e.scope(OTHER),
        aichat::MODULE,
        &json!({"enabled":true,"fortune":true}),
    )
    .await?;
    let verse = r#"{"poem":["一帆风顺好行船","春风得意马蹄轻","贵人相助事业成","福星高照喜盈门"],"reading":"近期运势不错。"}"#;
    let told = |api: &Api| {
        of(&api.calls(), "sendMessage")
            .iter()
            .filter(|b| b["parse_mode"] == "HTML")
            .count()
    };
    let state = |e: &Engine, user: i64| {
        let e = e.clone();
        async move {
            let state: Option<String> = sqlx::query_scalar(
                &e.db
                    .sql("SELECT state FROM ai_fortunes WHERE tenant=? AND user_id=?"),
            )
            .bind(&e.tenant)
            .bind(user)
            .fetch_optional(&e.db.pool)
            .await?;
            Ok::<_, anyhow::Error>(state)
        }
    };
    // The same member in two groups at once (each group's lane runs beside
    // the others'): one draw.
    let (here, there) = (
        update(10, message_in(CHAT, 10, MEMBER, "抽签", AT)),
        update(11, message_in(OTHER, 11, MEMBER, "抽签", AT)),
    );
    let (first, second) = tokio::join!(e.handle(&here, AT), e.handle(&there, AT));
    first?;
    second?;
    assert_eq!(chat_jobs(&e).await?.len(), 1);
    brain.script([Ok(verse.into())]);
    run_all(&e, AT).await?;
    assert_eq!(told(&api), 1);
    // A draw two minutes old counts as cut short and is taken over (here in
    // the other group). The older job, run after all, tells nothing and
    // leaves the newer draw alone: cut short (a second attempt), or not.
    let later = AT + 120;
    for (user, id) in [(FRIEND, 20), (THIRD, 30)] {
        e.handle(&update(id, message_in(CHAT, id, user, "抽签", AT)), AT)
            .await?;
        e.handle(
            &update(id + 1, message_in(OTHER, id + 1, user, "抽签", later)),
            later,
        )
        .await?;
    }
    assert_eq!(chat_jobs(&e).await?.len(), 5);
    let older =
        e.db.claim_job(&e.tenant, AT)
            .await?
            .expect("the older draw");
    assert_eq!(older.id, format!("{}:fortune:{CHAT}:20", e.tenant));
    let interrupted = gouer::db::Job {
        attempts: 2,
        ..older
    };
    runtime::execute_job_at(&e, &interrupted, later).await?;
    assert_eq!(state(&e, FRIEND).await?.as_deref(), Some("pending"));
    brain.script([Ok(verse.into()), Ok(verse.into())]);
    run_all(&e, later).await?;
    assert_eq!(told(&api), 3, "one each");
    assert_eq!(state(&e, FRIEND).await?.as_deref(), Some("done"));
    assert_eq!(state(&e, THIRD).await?.as_deref(), Some("done"));
    let note: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:fortune:{CHAT}:30", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(note, "fortune taken over");
    Ok(())
}

#[tokio::test]
async fn old_conversations_and_fortunes_go_even_with_the_assistant_off() -> Result<()> {
    let (e, _, _) = setup().await?;
    for (message, role, reply_to, at) in [
        (10, "user", 0, AT),
        (50, "assistant", 10, AT),
        (11, "user", 0, AT + 3_600),
    ] {
        sqlx::query(&e.db.sql("INSERT INTO ai_chat_turns (tenant,chat_id,message_id,role,user_id,reply_to,content,at) VALUES (?,?,?,?,?,?,'原话',?)"))
            .bind(&e.tenant).bind(CHAT).bind(message).bind(role).bind(MEMBER).bind(reply_to).bind(at)
            .execute(&e.db.pool).await?;
    }
    sqlx::query(&e.db.sql("INSERT INTO ai_fortunes (tenant,user_id,day,chat_id,state,body,at) VALUES (?,?,'2027-01-15',?,'done','{}',?)"))
        .bind(&e.tenant).bind(MEMBER).bind(CHAT).bind(AT)
        .execute(&e.db.pool).await?;
    let fortunes = |e: &Engine| {
        let e = e.clone();
        async move {
            let n: i64 =
                sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM ai_fortunes WHERE tenant=?"))
                    .bind(&e.tenant)
                    .fetch_one(&e.db.pool)
                    .await?;
            Ok::<_, anyhow::Error>(n)
        }
    };
    // Switched off, and nobody asks any more: the scheduler clears them.
    set(&e, json!({"enabled":false})).await?;
    runtime::schedule_once(&e, AT + 86_400 + 60).await?;
    assert!(turns(&e, CHAT, "assistant").await?.is_empty());
    assert_eq!(
        turns(&e, CHAT, "user").await?,
        [(11, MEMBER, 0, "原话".into())]
    );
    assert_eq!(fortunes(&e).await?, 1, "fortunes are kept eight days");
    runtime::schedule_once(&e, AT + 8 * 86_400 + 60).await?;
    assert!(turns(&e, CHAT, "user").await?.is_empty());
    assert_eq!(fortunes(&e).await?, 0);
    Ok(())
}

#[tokio::test]
async fn clearing_the_memory_forgets_the_shared_answers_too() -> Result<()> {
    let (e, _, brain) = setup().await?;
    set(&e, json!({"user_limit":20,"group_limit":60})).await?;
    // The same question within a minute shares one answer.
    for (id, from) in [(10, MEMBER), (11, FRIEND)] {
        e.handle(&said(id, from, "@test_bot 同一个问题"), AT)
            .await?;
        run_all(&e, AT).await?;
    }
    assert_eq!(brain.asked().len(), 1);
    // Cleared: it is asked afresh.
    e.handle(&click(1, OWNER, &format!("aic:{CHAT}:forgetyes")), AT)
        .await?;
    e.handle(&said(12, THIRD, "@test_bot 同一个问题"), AT)
        .await?;
    run_all(&e, AT).await?;
    assert_eq!(brain.asked().len(), 2);
    Ok(())
}
