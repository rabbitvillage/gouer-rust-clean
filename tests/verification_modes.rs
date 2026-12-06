//! 入群驗證的私聊作答與驗證碼 (09-28, 業主「入群验证可以改成私信验证吗／验证时长
//! 添加一个自定义／群内验证太乱了」): answered in private, the group only gets a
//! short notice linking to the private chat, where the member answers; a join
//! request is asked in private at once. 驗證碼 (four characters to type)
//! replaced 圖片; three wrong answers in a row change the code, nine lock it,
//! and only the timeout decides. 09-29 業主訂正: a switch picks 私聊 or 群內
//! (a new group's is 私聊, one from before stays 群內), every mode can be
//! answered in the group (a 驗證碼 picked among four buttons) but 智慧 and
//! WebApp. 語音 (步驟 8): four digits read aloud in one Ogg/Opus voice
//! message, typed in private or picked among four buttons in the group.
//! WebApp (步驟 9): a Mini App page opened from the private chat (or from
//! the group's notice with a short name), passed only with the data
//! Telegram signed with the bot's token. 智慧 (步驟 13): a question from the
//! bank answered in the member's own words in private, a standard answer
//! passing at once and any other judged by the owners' AI (a stand-in here,
//! `Judge`), a sum instead while their AI is off. Every test here sees the
//! deployment's WebApp set up (process-wide, `webapp_on`); without it, see
//! tests/feature_matrix.rs. Both databases (TEST_DATABASE_URL).
use anyhow::Result;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    db::Database,
    model::{Effect, Update},
    moderation::{
        ai::{self, Models},
        auth, smart, voice,
        webapp::{self, Outcome},
    },
    runtime::{self, execute_job_at},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};

/// A supergroup's long id, so the buttons are measured at their longest.
const CHAT: i64 = -1001234567890;
/// A second group run by the same bot (乙群).
const CHAT2: i64 = -1001234567891;
const OWNER: i64 = 1;
const MEMBER: i64 = 42;
const OTHER: i64 = 43;
const BOT: i64 = 99;
const AT: i64 = 1_800_000_000;
const PERMISSIONS: &str = r#"{"can_send_messages":true,"can_send_photos":true}"#;
/// The deployment's WebApp: the bot's token (whose key signs the pages'
/// data), the public address and the Mini App's short name.
const TOKEN: &str = "123456789:AAwebAppVerificationTestToken000";
const WEBAPP_URL: &str = "https://verify.example.com";
const SHORT: &str = "verify";

/// An upload: its method, multipart field, file name and bytes.
type Upload = (String, String, String, Vec<u8>);
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    uploads: Mutex<Vec<Upload>>,
    sequence: AtomicI64,
    /// The platform refuses voice messages (400), as for a member whose
    /// privacy settings take them from no one (Telegram Premium).
    refuse_voice: AtomicBool,
    /// The connection drops once the platform has a ban: it is carried out,
    /// and its answer never comes (`ApiError::Transport`).
    lose_ban: AtomicBool,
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
    /// Message ids deleted in `chat`.
    fn deleted(&self, chat: i64) -> Vec<i64> {
        let mut ids = vec![];
        for body in self.sent("deleteMessages", chat) {
            ids.extend(
                body["message_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_i64),
            );
        }
        for body in self.sent("deleteMessage", chat) {
            ids.extend(body["message_id"].as_i64());
        }
        ids
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        if method == "sendVoice" && self.refuse_voice.load(Ordering::SeqCst) {
            return Err(ApiError::Rejected {
                code: 400,
                retry_after: None,
            });
        }
        if method == "banChatMember" && self.lose_ban.load(Ordering::SeqCst) {
            return Err(ApiError::Transport);
        }
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"甲群",
                "permissions":serde_json::from_str::<Value>(PERMISSIONS).unwrap()}),
            "getChatMemberCount" => json!(12),
            "sendMessage" | "sendPhoto" | "sendVoice" | "sendDocument" => {
                json!({"message_id":1000 + self.sequence.fetch_add(1, Ordering::SeqCst),
                "date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        filename: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.uploads
            .lock()
            .unwrap()
            .push((method.into(), field.into(), filename.into(), bytes));
        self.call(method, body).await
    }
}
/// The deployment's WebApp set up and its port taken, for the whole test
/// binary (the setting is process-wide; the first test to start sets it).
fn webapp_on() {
    webapp::set_global(Some(
        webapp::Config::parse(WEBAPP_URL, "127.0.0.1:0", Some(SHORT), TOKEN).unwrap(),
    ));
    webapp::set_ready(true);
}
async fn setup_named(username: &str, settings: Value) -> Result<(Engine, Arc<Api>)> {
    setup_with(username, settings, Arc::default()).await
}
async fn setup_with(
    username: &str,
    settings: Value,
    ai: Arc<ai::Service>,
) -> Result<(Engine, Arc<Api>)> {
    webapp_on();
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
        username: username.into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai,
    };
    e.bind(CHAT, OWNER).await?;
    // Null: the group never stored any.
    if !settings.is_null() {
        e.db.put_settings(&e.scope(CHAT), "verification", &settings)
            .await?;
    }
    for (user, language) in [(OWNER, "zh-CN"), (MEMBER, "zh-CN"), (OTHER, "zh-CN")] {
        let person: gouer::model::User =
            serde_json::from_value(json!({"id":user,"first_name":"P"}))?;
        e.db.save_user(&e.tenant, &person).await?;
        e.db.set_preferences(&e.tenant, user, language, "Asia/Shanghai")
            .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
async fn setup(settings: Value) -> Result<(Engine, Arc<Api>)> {
    setup_named("test_bot", settings).await
}
/// A new group's settings with `fields` changed, as its page stores them:
/// every field, 驗證位置 私聊 included.
fn new_group(fields: Value) -> Value {
    let mut value = settings::defaults("verification").unwrap();
    for (k, v) in fields.as_object().unwrap() {
        value[k] = v.clone();
    }
    value
}
/// A new group that chose 驗證碼 (answered in private).
fn captcha() -> Value {
    new_group(json!({"enabled":true,"mode":"captcha"}))
}
/// A new group that chose 語音 (answered in private).
fn voice() -> Value {
    new_group(json!({"enabled":true,"mode":"voice"}))
}
/// A new group that chose 智慧 (always answered in private).
fn smart_mode() -> Value {
    new_group(json!({"enabled":true,"mode":"smart"}))
}
/// The owners' AI service stand-in for 智慧 (the key's seal is this bot's).
const SECRET: [u8; 32] = [7; 32];
/// 智慧's AI judge: two review models race, one never giving a verdict; the
/// other finds 「十二个月」 right and 「不知道」 wrong and has none for
/// anything else. What it was asked is kept.
#[derive(Default)]
struct Judge {
    asked: Mutex<Vec<(String, String, String)>>,
}
impl Judge {
    fn asked(&self) -> Vec<(String, String, String)> {
        self.asked.lock().unwrap().clone()
    }
}
#[async_trait]
impl Models for Judge {
    fn screen_model(&self) -> String {
        "screen".into()
    }
    fn review_models(&self) -> Vec<String> {
        vec!["quiet".into(), "judge".into()]
    }
    async fn screen(&self, _text: &str) -> Option<f64> {
        None
    }
    async fn review(&self, _model: &str, _text: &str) -> Option<(bool, i64, String)> {
        None
    }
    async fn judge_answer(
        &self,
        model: &str,
        question: &str,
        expected: &str,
        answer: &str,
    ) -> Option<bool> {
        if model == "quiet" {
            return None;
        }
        self.asked
            .lock()
            .unwrap()
            .push((question.into(), expected.into(), answer.into()));
        match answer {
            "十二个月" => Some(true),
            "不知道" => Some(false),
            _ => None,
        }
    }
}
/// A group of `settings` whose bot has the owners' AI service behind
/// `judge` (not filled in yet: see `ai_switch`).
async fn setup_ai(settings: Value, judge: Arc<Judge>) -> Result<(Engine, Arc<Api>)> {
    setup_with(
        "test_bot",
        settings,
        Arc::new(ai::Service::with_models(SECRET, judge)),
    )
    .await
}
/// The owners' AI service filled in on /ai, switched on or off.
async fn ai_switch(e: &Engine, on: bool) -> Result<()> {
    let config = ai::ServiceConfig {
        enabled: on,
        key: e.ai.seal(&e.tenant, "sk-test-key-0000")?,
        key_hint: "0000".into(),
        ..Default::default()
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await
}
/// `user`'s 智慧 challenge asks question `id` instead of the one drawn.
async fn ask(e: &Engine, user: i64, id: &str) -> Result<()> {
    let mut c = challenge(e, user).await?;
    c.question = id.into();
    sqlx::query(
        &e.db
            .sql("UPDATE verifications SET body=? WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(serde_json::to_string(&c)?)
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}
/// The AI judge's jobs (`verify_judge`): id, state and last error.
async fn judge_jobs(e: &Engine) -> Result<Vec<(String, String, String)>> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT id,state,COALESCE(last_error,'') FROM jobs WHERE tenant=? AND kind=? ORDER BY id",
    ))
    .bind(&e.tenant)
    .bind(smart::KIND)
    .fetch_all(&e.db.pool)
    .await?)
}
/// What a refused setting click said, as a page's hint or as the error.
async fn refusal(e: &Engine, update: &Update) -> String {
    match e.handle(update, AT).await {
        Ok(effects) => effects
            .iter()
            .map(|x| x.body.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        Err(error) => gouer::bot::editor::error_text(&error, "zh-CN").unwrap_or_default(),
    }
}
/// The texts `user`'s private chat received, in order.
fn told(api: &Api, user: i64) -> Vec<String> {
    api.sent("sendMessage", user)
        .iter()
        .filter_map(|b| b["text"].as_str().map(str::to_owned))
        .collect()
}
/// `user` joins the group by themself.
fn joined(id: i64, user: i64) -> Update {
    joined_in(id, CHAT, user)
}
fn joined_in(id: i64, chat: i64, user: i64) -> Update {
    let who = json!({"id":user,"first_name":"New","username":format!("new{user}")});
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":chat,"type":"supergroup","title":"甲群"},"from":who.clone(),"date":AT,
        "old_chat_member":{"status":"left","user":who.clone()},
        "new_chat_member":{"status":"member","user":who}}}))
    .unwrap()
}
/// `user` leaves the group (after joining at `AT`).
fn left(id: i64, user: i64) -> Update {
    let who = json!({"id":user,"first_name":"New","username":format!("new{user}")});
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":who.clone(),"date":AT + 2,
        "old_chat_member":{"status":"member","user":who.clone()},
        "new_chat_member":{"status":"left","user":who}}}))
    .unwrap()
}
/// `user` asks to join (the group approves requests).
fn request(id: i64, user: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_join_request":{
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
        "from":{"id":user,"first_name":"New"},"date":AT,"user_chat_id":user}}))
    .unwrap()
}
/// `from` writes `text` in their private chat with the bot.
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"P"},"text":text}}))
    .unwrap()
}
/// `from` presses a button of the bot's message in the group.
fn click_in_group(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("c{id}"),
        "from":{"id":from,"first_name":"New"},"data":data,
        "message":{"message_id":7,"date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
        "from":{"id":BOT,"is_bot":true},"caption":"question"}}}),
    )
    .unwrap()
}
/// `from` presses a button of the bot's message in their private chat.
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("c{id}"),
        "from":{"id":from,"first_name":"P"},"data":data,
        "message":{"message_id":7,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}),
    )
    .unwrap()
}
/// Handle as the bot does: the effects are queued, then every due job runs.
async fn dispatch(e: &Engine, update: &Update, at: i64) -> Result<Vec<Effect>> {
    e.db.receive(&e.tenant, update).await?;
    let effects = e.handle(update, at).await?;
    e.db.complete_update(&e.tenant, update.update_id, &effects)
        .await?;
    pump(e, at).await?;
    Ok(effects)
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..200 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("job queue did not become idle")
}
async fn challenge(e: &Engine, user: i64) -> Result<auth::Challenge> {
    challenge_in(e, CHAT, user).await
}
async fn challenge_in(e: &Engine, chat: i64, user: i64) -> Result<auth::Challenge> {
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?;
    Ok(serde_json::from_str(&body)?)
}
async fn state(e: &Engine, user: i64) -> Result<String> {
    state_in(e, CHAT, user).await
}
async fn state_in(e: &Engine, chat: i64, user: i64) -> Result<String> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?)
}
/// The `/start` that opens `user`'s challenge in `chat`.
async fn link(e: &Engine, chat: i64, user: i64) -> Result<String> {
    Ok(format!(
        "/start v_{chat}_{}",
        challenge_in(e, chat, user).await?.nonce
    ))
}
/// The queued effects whose job id starts with `prefix`, in order.
async fn queued(e: &Engine, prefix: &str) -> Result<Vec<Effect>> {
    let bodies: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{prefix}%"))
        .fetch_all(&e.db.pool)
        .await?;
    bodies
        .iter()
        .map(|b| Ok(serde_json::from_str(b)?))
        .collect()
}
/// A job's effect and the job it waits for.
async fn job(e: &Engine, id: &str) -> Result<Option<(Effect, String)>> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        &e.db
            .sql("SELECT body,depends_on FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(id)
    .fetch_optional(&e.db.pool)
    .await?;
    row.map(|(body, parent)| Ok((serde_json::from_str(&body)?, parent.unwrap_or_default())))
        .transpose()
}
/// The message a slot holds (the group's notice, the private question).
async fn slot(e: &Engine, name: &str) -> Result<Option<(i64, i64)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT chat_id,message_id FROM message_slots WHERE tenant=? AND slot=?"),
    )
    .bind(&e.tenant)
    .bind(name)
    .fetch_optional(&e.db.pool)
    .await?)
}
async fn audits(e: &Engine, action: &str) -> Result<Vec<Value>> {
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action=?"),
    )
    .bind(&e.tenant)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    bodies
        .iter()
        .map(|b| Ok(serde_json::from_str(b)?))
        .collect()
}
/// The texts of the private hints among `effects`.
fn hints(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter(|x| x.method == "sendMessage" && x.body["_after_send"]["hint"] == true)
        .map(|x| x.body["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}
fn answer_text(effects: &[Effect]) -> String {
    effects
        .iter()
        .find(|x| x.method == "answerCallbackQuery")
        .and_then(|x| x.body["text"].as_str())
        .unwrap_or_default()
        .to_owned()
}
/// Every button's callback data and link in `effect`.
fn buttons(effect: &Effect) -> Vec<Value> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| row.as_array().cloned().unwrap_or_default())
        .collect()
}
/// A member joins and follows the link in the group's notice; the question
/// the private chat got.
async fn open(e: &Engine, user: i64, id: i64) -> Result<Effect> {
    dispatch(e, &joined(id, user), AT).await?;
    let nonce = challenge(e, user).await?.nonce;
    let effects = dispatch(
        e,
        &private(id + 1, user, &format!("/start v_{CHAT}_{nonce}")),
        AT + 1,
    )
    .await?;
    Ok(effects
        .into_iter()
        .find(|x| matches!(x.method.as_str(), "sendPhoto" | "sendVoice" | "sendMessage"))
        .expect("the question"))
}
/// A wrong code (never among the characters drawn).
const WRONG: &str = "0000";

#[tokio::test]
async fn captcha_goes_to_private_chat_and_the_typed_code_passes() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(c.mode, auth::Mode::Captcha);
    assert_eq!(c.destination, MEMBER);
    assert_eq!(c.shown_at, 0);
    // In the group: muted, and a notice whose only button links to the
    // private chat; nothing to answer there.
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendMessage"]);
    let notice = &started[1];
    assert_eq!(notice.body["chat_id"], CHAT);
    let links = buttons(notice);
    assert_eq!(links.len(), 1);
    assert_eq!(
        links[0]["url"],
        format!("https://t.me/test_bot?start=v_{CHAT}_{}", c.nonce)
    );
    assert!(!notice.body.to_string().contains("\"v:"));
    let text = notice.body["text"].as_str().unwrap();
    assert!(
        text.contains("tg://user?id=42") && text.contains("2 分鐘"),
        "{text}"
    );
    let (group, gate) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .expect("the notice is kept");
    assert_eq!(group, CHAT);
    // The link: the picture in the private chat, in the member's language.
    let effects = dispatch(
        &e,
        &private(2, MEMBER, &format!("/start v_{CHAT}_{}", c.nonce)),
        AT + 1,
    )
    .await?;
    let photo = effects
        .iter()
        .find(|x| x.method == "sendPhoto")
        .expect("the picture");
    assert_eq!(photo.body["chat_id"], MEMBER);
    assert_eq!(photo.body["_upload"]["field"], "photo");
    let png = STANDARD.decode(photo.body["_upload"]["base64"].as_str().unwrap())?;
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let caption = photo.body["caption"].as_str().unwrap();
    assert!(
        caption.contains("个字符") && caption.contains("甲群"),
        "{caption}"
    );
    let refresh = buttons(photo);
    assert_eq!(
        refresh[0]["callback_data"],
        format!("vr:{CHAT}:{}", c.nonce)
    );
    assert!(
        refresh
            .iter()
            .all(|b| b["callback_data"].as_str().unwrap().len() <= 64)
    );
    assert_eq!(
        photo.body["_after_send"]["replace_slot"],
        format!("verify-dm:{CHAT}:{}", c.nonce)
    );
    // The /start itself is removed.
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 2)
    );
    let shown = challenge(&e, MEMBER).await?;
    assert_eq!(shown.shown_at, AT + 1);
    let (_, question) = slot(&e, &format!("verify-dm:{CHAT}:{}", c.nonce))
        .await?
        .expect("the private question is kept");
    // Typed lower case, spaced, the first character full-width: it passes.
    let mut typed: Vec<String> = shown
        .answer
        .to_lowercase()
        .chars()
        .map(|c| c.to_string())
        .collect();
    typed[0] = char::from_u32(typed[0].chars().next().unwrap() as u32 + 0xFEE0)
        .unwrap()
        .to_string();
    let effects = e
        .handle(&private(3, MEMBER, &typed.join(" ")), AT + 2)
        .await?;
    assert!(hints(&effects).is_empty(), "{effects:?}");
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 3)
    );
    assert_eq!(state(&e, MEMBER).await?, "passed");
    // The release keeps its id and effect; the private confirmation waits
    // for it.
    let pass = format!("{}:verify-pass:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce);
    let (release, _) = job(&e, &pass).await?.expect("the release");
    assert_eq!(release.method, "restrictChatMember");
    assert_eq!(
        release.body["permissions"],
        serde_json::from_str::<Value>(PERMISSIONS)?
    );
    let (notice, parent) = job(
        &e,
        &format!("{}:verify-pass-dm:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce),
    )
    .await?
    .expect("the private confirmation");
    assert_eq!(parent, pass);
    assert_eq!(notice.body["chat_id"], MEMBER);
    assert_eq!(notice.body["text"], "✅ 验证通过，可以回群聊天了。");
    pump(&e, AT + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(api.deleted(CHAT).contains(&gate), "the group's notice goes");
    assert!(api.deleted(MEMBER).contains(&question), "the question goes");
    assert!(
        api.sent("sendMessage", MEMBER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，可以回群聊天了。")
    );
    assert_eq!(audits(&e, "verification_passed").await?.len(), 1);
    // Typing it again does nothing more.
    assert!(
        e.handle(&private(4, MEMBER, &shown.answer), AT + 3)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn wrong_codes_rotate_after_three_and_lock_after_nine() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    open(&e, MEMBER, 1).await?;
    let first = challenge(&e, MEMBER).await?;
    let mut id = 10;
    let mut wrong = |at: i64| {
        id += 1;
        let e = e.clone();
        async move { e.handle(&private(id, MEMBER, WRONG), at).await }
    };
    // First and second: a hint, the same code.
    for n in 1..=2 {
        let effects = wrong(AT + 2).await?;
        assert_eq!(hints(&effects), ["❌ 答案不正确，请再试一次。"]);
        assert!(effects.iter().any(|x| x.method == "deleteMessage"));
        let c = challenge(&e, MEMBER).await?;
        assert_eq!((c.attempts, c.wrong_total), (n, n));
        assert_eq!(c.answer, first.answer);
    }
    // Third in a row: a new code, shown in place of the old picture.
    let effects = wrong(AT + 2).await?;
    assert_eq!(hints(&effects), ["❌ 连续答错 3 次，已换一题。"]);
    let photo = effects
        .iter()
        .find(|x| x.method == "sendPhoto")
        .expect("a new picture");
    assert_eq!(
        photo.body["_after_send"]["replace_slot"],
        format!("verify-dm:{CHAT}:{}", first.nonce)
    );
    let rotated = challenge(&e, MEMBER).await?;
    assert_ne!(rotated.answer, first.answer);
    assert_eq!((rotated.attempts, rotated.wrong_total), (0, 3));
    assert_eq!(rotated.nonce, first.nonce);
    // Up to nine in all: locked, and nothing counts any more.
    for _ in 4..=8 {
        wrong(AT + 3).await?;
    }
    assert_eq!(challenge(&e, MEMBER).await?.wrong_total, 8);
    let effects = wrong(AT + 3).await?;
    assert_eq!(
        hints(&effects),
        ["❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。"]
    );
    assert_eq!(audits(&e, "verification_locked").await?.len(), 1);
    let locked = challenge(&e, MEMBER).await?;
    assert_eq!(locked.wrong_total, 9);
    let effects = e
        .handle(&private(40, MEMBER, &locked.answer), AT + 4)
        .await?;
    assert_eq!(
        hints(&effects),
        ["❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。"]
    );
    assert_eq!(state(&e, MEMBER).await?, "pending");
    assert_eq!(challenge(&e, MEMBER).await?.wrong_total, 9);
    assert_eq!(audits(&e, "verification_locked").await?.len(), 1);
    // 🔄 cannot unlock it.
    let effects = e
        .handle(
            &click(41, MEMBER, &format!("vr:{CHAT}:{}", first.nonce)),
            AT + 4,
        )
        .await?;
    assert_eq!(
        answer_text(&effects),
        "❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。"
    );
    // Nothing earlier than the timeout; then the group's rule (kick).
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &first.nonce, AT + 60).await?;
    assert_eq!(state(&e, MEMBER).await?, "pending");
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &first.nonce, AT + 120).await?;
    pump(&e, AT + 120).await?;
    assert_eq!(state(&e, MEMBER).await?, "expired");
    assert_eq!(api.sent("banChatMember", CHAT).len(), 1);
    assert_eq!(api.sent("unbanChatMember", CHAT).len(), 1);
    Ok(())
}

#[tokio::test]
async fn only_the_newcomer_opens_and_answers_their_challenge() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    let link = format!("/start v_{CHAT}_{}", c.nonce);
    // Before the member opened it, what they type is not an answer.
    assert!(
        e.handle(&private(2, MEMBER, "ABCD"), AT + 1)
            .await?
            .is_empty()
    );
    // Someone else following the same link is told it is not theirs; no
    // error (nothing to retry) and the challenge stays unshown.
    for (id, payload) in [
        (3, link.clone()),
        (4, "/start v_abc".to_owned()),
        (5, format!("/start v_{CHAT}_000000000000")),
        (6, format!("/start v_{}_{}", -CHAT, c.nonce)),
    ] {
        let effects = e.handle(&private(id, OTHER, &payload), AT + 1).await?;
        assert_eq!(hints(&effects), ["这个验证已失效或不是你的。"], "{payload}");
    }
    assert_eq!(challenge(&e, MEMBER).await?.shown_at, 0);
    // The member opens it; the other one typing the code changes nothing.
    dispatch(&e, &private(7, MEMBER, &link), AT + 2).await?;
    let shown = challenge(&e, MEMBER).await?;
    assert!(
        e.handle(&private(8, OTHER, &shown.answer), AT + 3)
            .await?
            .is_empty()
    );
    assert_eq!(state(&e, MEMBER).await?, "pending");
    // A forged answer button does not pass a code that has to be typed.
    assert!(!auth::answer(&e.db, &e.scope(CHAT), MEMBER, MEMBER, &c.nonce, 0, AT + 3).await?);
    // An administrator's settings input goes on as before.
    dispatch(
        &e,
        &click(9, OWNER, &format!("f:{CHAT}:verification:timeout_seconds")),
        AT + 3,
    )
    .await?;
    dispatch(&e, &private(10, OWNER, "90"), AT + 3).await?;
    let saved: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(saved.timeout_seconds, 90);
    // The member's own answer passes.
    dispatch(&e, &private(11, MEMBER, &shown.answer), AT + 4).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    // Later links to it are gone.
    let effects = e.handle(&private(12, MEMBER, &link), AT + 5).await?;
    assert_eq!(hints(&effects), ["这个验证已失效或不是你的。"]);
    assert!(api.sent("sendPhoto", OTHER).is_empty());
    Ok(())
}

#[tokio::test]
async fn join_requests_get_the_private_challenge_at_once() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    dispatch(&e, &request(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert!(c.join_request);
    assert_eq!(c.shown_at, AT);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["sendPhoto"], "no notice, no mute in the group");
    assert_eq!(started[0].body["chat_id"], MEMBER);
    assert!(api.sent("sendMessage", CHAT).is_empty());
    assert!(api.sent("restrictChatMember", CHAT).is_empty());
    assert_eq!(api.sent("sendPhoto", MEMBER).len(), 1);
    // The right code: approved, and told in private.
    dispatch(&e, &private(2, MEMBER, &c.answer), AT + 1).await?;
    assert_eq!(api.sent("approveChatJoinRequest", CHAT).len(), 1);
    assert!(
        api.sent("sendMessage", MEMBER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，已批准你的入群申请。")
    );
    // Another request left to time out: declined, and told in private.
    dispatch(&e, &request(3, OTHER), AT).await?;
    let late = challenge(&e, OTHER).await?;
    auth::expire(&e.db, &e.scope(CHAT), OTHER, &late.nonce, AT + 120).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:{OTHER}", e.tenant)).await?;
    let methods: Vec<&str> = expired.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["declineChatJoinRequest", "sendMessage"]);
    assert_eq!(expired[1].body["chat_id"], OTHER);
    assert_eq!(
        expired[1].body["text"],
        "⏱ 验证超时，入群申请已被拒绝，可以重新申请。"
    );
    pump(&e, AT + 120).await?;
    assert_eq!(api.sent("declineChatJoinRequest", CHAT).len(), 1);
    let question = api.sent("sendPhoto", OTHER);
    assert_eq!(question.len(), 1);
    Ok(())
}

#[tokio::test]
async fn refresh_sends_a_new_code_up_to_the_limit() -> Result<()> {
    let (e, _) = setup(captcha()).await?;
    let picture = |effect: &Effect| {
        effect.body["_upload"]["base64"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = picture(&open(&e, MEMBER, 1).await?);
    // Following the link again shows the very same picture: no fresh noise
    // to pile up against the limit on new ones.
    let again = dispatch(
        &e,
        &private(3, MEMBER, &link(&e, CHAT, MEMBER).await?),
        AT + 2,
    )
    .await?;
    let again = again.iter().find(|x| x.method == "sendPhoto").unwrap();
    assert!(picture(again) == first, "the same picture");
    assert_eq!(challenge(&e, MEMBER).await?.refreshes, 0);
    e.handle(&private(5, MEMBER, WRONG), AT + 2).await?;
    let before = challenge(&e, MEMBER).await?;
    assert_eq!(before.attempts, 1);
    let data = format!("vr:{CHAT}:{}", before.nonce);
    assert!(data.len() <= 64);
    let mut last = before.answer.clone();
    let mut shown = first;
    for n in 1..=auth::MAX_REFRESH {
        let effects = e.handle(&click(10 + n, MEMBER, &data), AT + 3).await?;
        // The answer is the button's own pop-up, then the new picture.
        assert_eq!(effects[0].method, "answerCallbackQuery");
        assert_eq!(answer_text(&effects), "已换新。");
        let photo = effects
            .iter()
            .find(|x| x.method == "sendPhoto")
            .expect("a new picture");
        assert_eq!(photo.body["chat_id"], MEMBER);
        assert!(picture(photo) != shown, "a new picture");
        shown = picture(photo);
        let c = challenge(&e, MEMBER).await?;
        assert_ne!(c.answer, last);
        assert_eq!((c.attempts, c.refreshes, c.wrong_total), (0, n, 1));
        last = c.answer;
    }
    let effects = e.handle(&click(20, MEMBER, &data), AT + 3).await?;
    assert_eq!(answer_text(&effects), "换太多次了，请回答当前的题目。");
    assert!(effects.iter().all(|x| x.method != "sendPhoto"));
    assert_eq!(challenge(&e, MEMBER).await?.answer, last);
    // Nobody else's button.
    let effects = e.handle(&click(21, OTHER, &data), AT + 3).await?;
    assert_eq!(answer_text(&effects), "这个验证已失效或不是你的。");
    // The last code still passes.
    dispatch(&e, &private(22, MEMBER, &last), AT + 4).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    Ok(())
}

#[tokio::test]
async fn private_challenges_expire_like_the_others() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    let (_, gate) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .unwrap();
    let (_, question) = slot(&e, &format!("verify-dm:{CHAT}:{}", c.nonce))
        .await?
        .unwrap();
    // Not yet due: nothing.
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &c.nonce, AT + 119).await?;
    assert!(
        queued(&e, &format!("{}:verify-expire:", e.tenant))
            .await?
            .is_empty()
    );
    // Due: kicked (banned, then let back), the notice and the question go,
    // and the member is told in private.
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &c.nonce, AT + 120).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = expired.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["banChatMember", "unbanChatMember", "sendMessage"]);
    assert_eq!(expired[2].body["text"], "⏱ 验证超时。");
    pump(&e, AT + 120).await?;
    assert!(api.deleted(CHAT).contains(&gate));
    assert!(api.deleted(MEMBER).contains(&question));
    // With the ban on and the link never followed: banned, nothing private.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &new_group(json!({"enabled":true,"mode":"captcha","timeout_ban":true})),
    )
    .await?;
    dispatch(&e, &joined(30, OTHER), AT).await?;
    let unseen = challenge(&e, OTHER).await?;
    auth::expire(&e.db, &e.scope(CHAT), OTHER, &unseen.nonce, AT + 120).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:{OTHER}", e.tenant)).await?;
    let methods: Vec<&str> = expired.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["banChatMember"]);
    // Buttons in private (a new group's default) time out the same way.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &new_group(json!({"enabled":true})),
    )
    .await?;
    open(&e, 44, 40).await?;
    let button = challenge(&e, 44).await?;
    assert_eq!(button.mode, auth::Mode::Button);
    auth::expire(&e.db, &e.scope(CHAT), 44, &button.nonce, AT + 120).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:44", e.tenant)).await?;
    let methods: Vec<&str> = expired.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["banChatMember", "unbanChatMember", "sendMessage"]);
    Ok(())
}

/// 逾時踢出的保險 (10-08): the kick is a ban and the release that follows
/// it, and a release never sent would leave the ban for good. The ban now
/// ends by itself a minute after it is sent, as a manual or an automatic
/// kick's does.
#[tokio::test]
async fn a_timeout_kick_ends_by_itself_when_its_release_is_never_sent() -> Result<()> {
    let (e, api) = setup(captcha()).await?;
    open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &c.nonce, AT + 120).await?;
    // The platform has the ban, and its answer is lost: the release waits
    // on an outcome nobody knows, and is not sent.
    api.lose_ban.store(true, Ordering::SeqCst);
    // Sent late (a backlog, a restart): the minute counts from the send,
    // since the platform keeps for good a ban ending in under 30 seconds.
    pump(&e, AT + 150).await?;
    let bans = api.sent("banChatMember", CHAT);
    assert_eq!(bans.len(), 1);
    assert!(api.sent("unbanChatMember", CHAT).is_empty());
    assert_eq!(bans[0]["until_date"], AT + 150 + 60);
    // Nothing of this bot's own bookkeeping reaches the platform.
    assert!(
        bans[0]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with('_'))
    );
    Ok(())
}

#[tokio::test]
async fn a_timeout_kick_is_released_at_once_and_a_timeout_ban_stays() -> Result<()> {
    // 踢出: the ban carries its own end, and the release follows it.
    let (e, api) = setup(captcha()).await?;
    open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    auth::expire(&e.db, &e.scope(CHAT), MEMBER, &c.nonce, AT + 120).await?;
    pump(&e, AT + 120).await?;
    let bans = api.sent("banChatMember", CHAT);
    assert_eq!(bans.len(), 1);
    assert_eq!(bans[0]["until_date"], AT + 120 + 60);
    let releases = api.sent("unbanChatMember", CHAT);
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0]["only_if_banned"], true);
    assert!(releases[0].get("until_date").is_none());
    // 封禁: for good, as the group chose.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &new_group(json!({"enabled":true,"mode":"captcha","timeout_ban":true})),
    )
    .await?;
    dispatch(&e, &joined(30, OTHER), AT).await?;
    let banned = challenge(&e, OTHER).await?;
    auth::expire(&e.db, &e.scope(CHAT), OTHER, &banned.nonce, AT + 120).await?;
    pump(&e, AT + 120).await?;
    let bans = api.sent("banChatMember", CHAT);
    assert_eq!(bans.len(), 2);
    assert_eq!(bans[1]["user_id"], OTHER);
    assert!(bans[1].get("until_date").is_none());
    assert_eq!(api.sent("unbanChatMember", CHAT).len(), 1);
    Ok(())
}

#[tokio::test]
async fn buttons_and_sums_are_answered_in_the_private_chat_by_default() -> Result<()> {
    let (e, api) = setup(new_group(json!({"enabled":true}))).await?;
    // 按鈕: the group only gets the notice with its link.
    let question = open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let notice = &started[1];
    assert!(
        buttons(notice)[0]["url"]
            .as_str()
            .unwrap()
            .contains("start=v_")
    );
    assert!(!notice.body.to_string().contains("\"v:"));
    assert_eq!(question.method, "sendMessage");
    assert_eq!(question.body["chat_id"], MEMBER);
    let text = question.body["text"].as_str().unwrap();
    assert!(text.contains("甲群") && text.contains("按钮"), "{text}");
    let keys = buttons(&question);
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["text"], "我是真人");
    let data = keys[0]["callback_data"].as_str().unwrap().to_owned();
    assert_eq!(data, format!("v:{CHAT}:{MEMBER}:{}:0", c.nonce));
    assert!(data.len() <= 64);
    // Pressed in the private chat: passed, released, notice and question gone.
    let effects = dispatch(&e, &click(3, MEMBER, &data), AT + 2).await?;
    assert_eq!(answer_text(&effects), "验证成功。");
    assert_eq!(state(&e, MEMBER).await?, "released");
    let restored = api.sent("restrictChatMember", CHAT);
    assert_eq!(
        restored.last().unwrap()["permissions"],
        serde_json::from_str::<Value>(PERMISSIONS)?
    );
    let (_, gate) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .unwrap();
    let (_, shown) = slot(&e, &format!("verify-dm:{CHAT}:{}", c.nonce))
        .await?
        .unwrap();
    assert!(api.deleted(CHAT).contains(&gate));
    assert!(api.deleted(MEMBER).contains(&shown));
    assert!(
        api.sent("sendMessage", MEMBER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，可以回群聊天了。")
    );
    // 數學題: the sum and its four answers in private; a wrong one is only
    // an alert, the right one passes.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &new_group(json!({"enabled":true,"mode":"math"})),
    )
    .await?;
    let question = open(&e, OTHER, 10).await?;
    let c = challenge(&e, OTHER).await?;
    assert!(
        question.body["text"]
            .as_str()
            .unwrap()
            .contains(&format!("{} = ?", c.question))
    );
    let keys = buttons(&question);
    assert_eq!(keys.len(), 4);
    let wrong = (c.correct + 1) % 4;
    let effects = e
        .handle(
            &click(20, OTHER, &format!("v:{CHAT}:{OTHER}:{}:{wrong}", c.nonce)),
            AT + 2,
        )
        .await?;
    assert_eq!(answer_text(&effects), "答案不正确，请重试。");
    assert_eq!(state(&e, OTHER).await?, "pending");
    let right = keys[c.correct]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    dispatch(&e, &click(21, OTHER, &right), AT + 3).await?;
    assert_eq!(state(&e, OTHER).await?, "released");
    Ok(())
}

#[tokio::test]
async fn the_group_place_keeps_answering_in_the_group() -> Result<()> {
    let (e, api) = setup(json!({"enabled":true,"mode":"math","place":"group"})).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(c.destination, CHAT);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let question = &started[1];
    assert_eq!(question.body["chat_id"], CHAT);
    assert!(
        question.body["text"]
            .as_str()
            .unwrap()
            .contains(&format!("{} = ?", c.question))
    );
    // It names its member (10-04).
    assert!(
        question.body["text"]
            .as_str()
            .unwrap()
            .starts_with(&format!("<a href=\"tg://user?id={MEMBER}\">New</a> ")),
        "{question:?}"
    );
    assert_eq!(question.body["parse_mode"], "HTML");
    assert_eq!(buttons(question).len(), 4);
    assert!(buttons(question).iter().all(|b| b.get("url").is_none()));
    // Pressed in the group: passed; nothing goes to the private chat.
    let right = buttons(question)[c.correct]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        auth::answer(
            &e.db,
            &e.scope(CHAT),
            MEMBER,
            MEMBER,
            &c.nonce,
            c.correct,
            AT + 1
        )
        .await?
    );
    assert!(right.starts_with(&format!("v:{CHAT}:{MEMBER}:")));
    pump(&e, AT + 1).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(api.sent("sendMessage", MEMBER).is_empty());
    assert!(
        job(
            &e,
            &format!("{}:verify-pass-dm:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce)
        )
        .await?
        .is_none()
    );
    Ok(())
}

/// 10-04 (the 業主: 兩個人先後進群，兩則「請按下按鈕完成入群驗證。」分不出哪
/// 一則是自己的): the button question in the group names its member, as a
/// mention, each newcomer their own; a name's `<` and `&` stay text.
#[tokio::test]
async fn the_button_question_in_the_group_names_each_newcomer() -> Result<()> {
    let (e, _) = setup(new_group(
        json!({"enabled":true,"mode":"button","place":"group"}),
    ))
    .await?;
    let arrives = |id: i64, user: i64, name: &str| -> Update {
        let who = json!({"id":user,"first_name":name});
        serde_json::from_value(json!({"update_id":id,"chat_member":{
            "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":who.clone(),"date":AT,
            "old_chat_member":{"status":"left","user":who.clone()},
            "new_chat_member":{"status":"member","user":who}}}))
        .unwrap()
    };
    dispatch(&e, &arrives(1, MEMBER, "小明"), AT).await?;
    dispatch(&e, &arrives(2, OTHER, "A<b>&B"), AT + 180).await?;
    for (user, name) in [(MEMBER, "小明"), (OTHER, "A&lt;b&gt;&amp;B")] {
        let c = challenge(&e, user).await?;
        assert_eq!((c.mode, c.destination), (auth::Mode::Button, CHAT));
        let started = queued(&e, &format!("{}:verify-start:{CHAT}:{user}", e.tenant)).await?;
        let question = started
            .iter()
            .find(|x| x.method == "sendMessage")
            .expect("the question in the group");
        assert_eq!(question.body["chat_id"], CHAT);
        assert_eq!(
            question.body["text"],
            format!("<a href=\"tg://user?id={user}\">{name}</a> 請按下按鈕完成入群驗證。")
        );
        assert_eq!(question.body["parse_mode"], "HTML");
        // Its one button is that member's.
        let keys = buttons(question);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0]["text"], "我是真人");
        assert!(
            keys[0]["callback_data"]
                .as_str()
                .unwrap()
                .starts_with(&format!("v:{CHAT}:{user}:"))
        );
    }
    Ok(())
}

/// 09-29 業主訂正: 驗證碼 in the group is the old 圖片: its picture posted
/// there with four codes to pick from, as many picks as the time allows.
#[tokio::test]
async fn captcha_in_the_group_shows_a_picture_with_four_choices() -> Result<()> {
    let (e, api) = setup(new_group(
        json!({"enabled":true,"mode":"captcha","place":"group"}),
    ))
    .await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.mode, c.destination, c.shown_at),
        (auth::Mode::Captcha, CHAT, 0)
    );
    // Muted, then the picture in the group (the deployment's language) with
    // four different codes, the member's the right one; no link, nothing
    // private.
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendPhoto"]);
    let photo = &started[1];
    assert_eq!(photo.body["chat_id"], CHAT);
    // The caption names its member (10-04).
    assert_eq!(
        photo.body["caption"],
        format!("<a href=\"tg://user?id={MEMBER}\">New</a> 請選出圖片中的驗證碼。")
    );
    assert_eq!(photo.body["parse_mode"], "HTML");
    let png = STANDARD.decode(photo.body["_upload"]["base64"].as_str().unwrap())?;
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        png,
        auth::captcha(&c.answer, c.picture)?,
        "the member's code"
    );
    let keys = buttons(photo);
    assert_eq!(keys.len(), 4);
    let labels: std::collections::HashSet<&str> =
        keys.iter().map(|k| k["text"].as_str().unwrap()).collect();
    assert_eq!(labels.len(), 4, "four different codes");
    assert!(labels.iter().all(|l| {
        l.len() == auth::CAPTCHA_LENGTH
            && l.chars()
                .all(|c| "23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(c))
    }));
    assert_eq!(keys[c.correct]["text"], c.answer.as_str());
    for (i, key) in keys.iter().enumerate() {
        let data = key["callback_data"].as_str().unwrap();
        assert_eq!(data, format!("v:{CHAT}:{MEMBER}:{}:{i}", c.nonce));
        assert!(data.len() <= 64);
        assert!(key.get("url").is_none());
    }
    let (_, question) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .expect("the question is kept");
    assert!(api.sent("sendMessage", MEMBER).is_empty());
    assert!(api.sent("sendPhoto", MEMBER).is_empty());
    // Picked wrong: only an alert, and again and again (no counting, no
    // new code, no lock: that is for codes typed in private).
    let wrong = (c.correct + 1) % 4;
    for id in 10..20 {
        let effects = dispatch(
            &e,
            &click_in_group(
                id,
                MEMBER,
                &format!("v:{CHAT}:{MEMBER}:{}:{wrong}", c.nonce),
            ),
            AT + 1,
        )
        .await?;
        assert_eq!(answer_text(&effects), "答案不正确，请重试。");
    }
    let after = challenge(&e, MEMBER).await?;
    assert_eq!(
        (after.answer.as_str(), after.attempts, after.wrong_total),
        (c.answer.as_str(), 0, 0)
    );
    assert_eq!(state(&e, MEMBER).await?, "pending");
    // Nothing of the private way answers it: typing the code, the link, 🔄.
    assert!(
        e.handle(&private(30, MEMBER, &c.answer), AT + 2)
            .await?
            .is_empty()
    );
    let effects = e
        .handle(
            &private(31, MEMBER, &format!("/start v_{CHAT}_{}", c.nonce)),
            AT + 2,
        )
        .await?;
    assert_eq!(hints(&effects), ["这个验证已失效或不是你的。"]);
    let effects = e
        .handle(
            &click(32, MEMBER, &format!("vr:{CHAT}:{}", c.nonce)),
            AT + 2,
        )
        .await?;
    assert_eq!(answer_text(&effects), "这个验证已失效或不是你的。");
    // Nor anyone else's press.
    assert!(
        auth::answer(
            &e.db,
            &e.scope(CHAT),
            OTHER,
            MEMBER,
            &c.nonce,
            c.correct,
            AT + 2
        )
        .await
        .is_err()
    );
    assert_eq!(state(&e, MEMBER).await?, "pending");
    // The right one: passed, the group's permissions back, the picture
    // removed; nothing in private.
    let right = keys[c.correct]["callback_data"].as_str().unwrap();
    let effects = dispatch(&e, &click_in_group(40, MEMBER, right), AT + 3).await?;
    assert_eq!(answer_text(&effects), "验证成功。");
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert_eq!(
        api.sent("restrictChatMember", CHAT).last().unwrap()["permissions"],
        serde_json::from_str::<Value>(PERMISSIONS)?
    );
    assert!(api.deleted(CHAT).contains(&question));
    assert!(api.sent("sendMessage", MEMBER).is_empty());
    assert!(
        job(
            &e,
            &format!("{}:verify-pass-dm:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce)
        )
        .await?
        .is_none()
    );
    // Left to time out: kicked, the picture removed, nothing in private.
    dispatch(&e, &joined(50, OTHER), AT).await?;
    let late = challenge(&e, OTHER).await?;
    let (_, late_question) = slot(&e, &format!("verify:{CHAT}:{}", late.nonce))
        .await?
        .unwrap();
    auth::expire(&e.db, &e.scope(CHAT), OTHER, &late.nonce, AT + 120).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:{OTHER}", e.tenant)).await?;
    let methods: Vec<&str> = expired.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["banChatMember", "unbanChatMember"]);
    pump(&e, AT + 120).await?;
    assert!(api.deleted(CHAT).contains(&late_question));
    assert!(api.sent("sendMessage", OTHER).is_empty());
    Ok(())
}

/// 智慧 and WebApp are answered in private whatever the group chose (09-29
/// 業主訂正): a group that stored one of them shows 私聊 ticked and 群内
/// locked, and cannot choose 群内 (WebApp came with 步驟 9, 智慧 with 步驟
/// 13); every other mode can.
#[tokio::test]
async fn smart_and_webapp_stay_private_even_when_group_is_chosen() -> Result<()> {
    assert_eq!(auth::PRIVATE_ONLY, ["smart", "webapp"]);
    let (e, _) = setup(Value::Null).await?;
    let page = |id: i64| {
        let e = e.clone();
        async move {
            let effects = e
                .handle(&click(id, OWNER, &format!("m:{CHAT}:verification")), AT)
                .await?;
            anyhow::Ok(
                effects
                    .into_iter()
                    .find(|x| x.body["text"].is_string())
                    .unwrap(),
            )
        }
    };
    let group = format!("s:{CHAT}:verification:place:group");
    for (n, (key, name)) in [("smart", "智慧"), ("webapp", "WebApp")]
        .into_iter()
        .enumerate()
    {
        let id = 10 * (n as i64 + 1);
        // Chosen with 私聊, or after the group had chosen 群内.
        for place in ["private", "group"] {
            e.db.put_settings(
                &e.scope(CHAT),
                "verification",
                &new_group(json!({"mode":key,"place":place})),
            )
            .await?;
            let shown = page(id).await?;
            let text = shown.body["text"].as_str().unwrap();
            assert!(
                text.contains(&format!("模式: {name}（私聊作答）")),
                "{text}"
            );
            assert!(buttons(&shown).iter().any(|b| b["text"] == "✅ 私聊"));
            let locked = buttons(&shown)
                .into_iter()
                .find(|b| b["text"] == "🔒 群内")
                .expect("群内 is locked");
            assert_eq!(locked["callback_data"], group);
            assert!(!shown.body.to_string().contains("✅ 群内"));
        }
        // A click on it says why, and changes nothing.
        e.db.put_settings(
            &e.scope(CHAT),
            "verification",
            &new_group(json!({"mode":key})),
        )
        .await?;
        let refused = e
            .handle(&click(id + 1, OWNER, &group), AT)
            .await
            .expect_err("answered in private");
        assert_eq!(
            gouer::bot::editor::error_text(&refused, "zh-CN").as_deref(),
            Some("此模式只能私聊作答。")
        );
        let current = settings::current(&e.db, &e.scope(CHAT), "verification").await?;
        assert_eq!(
            (&current["mode"], &current["place"]),
            (&json!(key), &json!("private"))
        );
    }
    // Every mode built so far can go either way.
    let info = auth::StartInfo {
        username: "test_bot".into(),
        ..Default::default()
    };
    for mode in [
        auth::Mode::Button,
        auth::Mode::Math,
        auth::Mode::Captcha,
        auth::Mode::Voice,
    ] {
        assert!(!mode.private_only(), "{mode:?}");
        for (place, private) in [(auth::Place::Group, false), (auth::Place::Private, true)] {
            let settings = auth::Settings {
                mode,
                place,
                ..Default::default()
            };
            let plan = auth::plan(&settings, false, &info);
            assert_eq!(
                (plan.mode, plan.private, plan.fallback),
                (mode, private, None)
            );
            // A request is always asked in private.
            assert!(auth::plan(&settings, true, &info).private);
        }
    }
    Ok(())
}

#[tokio::test]
async fn without_the_bots_username_the_challenge_stays_in_the_group() -> Result<()> {
    let (e, _) = setup_named("", captcha()).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    // No link to the private chat: the code is picked in the group (09-29:
    // every mode built so far can be), on record.
    assert_eq!(c.mode, auth::Mode::Captcha);
    assert_eq!(c.destination, CHAT);
    assert_eq!(c.options.len(), 4);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(started[1].method, "sendPhoto");
    assert!(
        started[1]
            .body
            .to_string()
            .contains(&format!("v:{CHAT}:{MEMBER}:"))
    );
    let fallback = audits(&e, "verification_mode_fallback").await?;
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0]["from"], "captcha");
    assert_eq!(fallback[0]["to"], "captcha");
    assert_eq!(fallback[0]["place"], "group");
    assert_eq!(fallback[0]["reason"], "no_username");
    // A repeated join event records nothing new.
    dispatch(&e, &joined(2, MEMBER), AT).await?;
    assert_eq!(audits(&e, "verification_mode_fallback").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn outside_a_restricted_deployment_the_member_answers_in_the_group() -> Result<()> {
    // GOUER_ACCESS=restricted: only listed users' private chats are in
    // scope, so an unlisted newcomer could never see a private question.
    let (mut e, _) = setup(captcha()).await?;
    e.access = Access::restricted([CHAT], [OWNER, OTHER])?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Captcha, CHAT));
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let question = started[1].body.to_string();
    assert!(
        question.contains(&format!("v:{CHAT}:{MEMBER}:")),
        "{question}"
    );
    assert!(!question.contains("start=v_"), "{question}");
    let fallback = audits(&e, "verification_mode_fallback").await?;
    assert_eq!(fallback.len(), 1);
    assert_eq!(
        (
            &fallback[0]["from"],
            &fallback[0]["to"],
            &fallback[0]["reason"]
        ),
        (
            &json!("captcha"),
            &json!("captcha"),
            &json!("private_out_of_scope")
        )
    );
    // Buttons stay buttons, in the group.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &new_group(json!({"enabled":true})),
    )
    .await?;
    dispatch(&e, &joined(2, 44), AT).await?;
    let c = challenge(&e, 44).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Button, CHAT));
    // A listed user still answers in private.
    e.db.put_settings(&e.scope(CHAT), "verification", &captcha())
        .await?;
    dispatch(&e, &joined(3, OTHER), AT).await?;
    let c = challenge(&e, OTHER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Captcha, OTHER));
    assert_eq!(audits(&e, "verification_mode_fallback").await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn two_groups_waiting_each_take_their_own_code() -> Result<()> {
    let (e, _) = setup(captcha()).await?;
    e.bind(CHAT2, OWNER).await?;
    e.db.put_settings(&e.scope(CHAT2), "verification", &captcha())
        .await?;
    let wrongs = |user: i64| {
        let e = e.clone();
        async move {
            anyhow::Ok((
                challenge_in(&e, CHAT, user).await?.wrong_total,
                challenge_in(&e, CHAT2, user).await?.wrong_total,
            ))
        }
    };
    // 甲 opened first, 乙 last: 甲's code still passes 甲, and 乙 is left
    // as it was.
    for (id, chat) in [(1, CHAT), (2, CHAT2)] {
        dispatch(&e, &joined_in(id, chat, MEMBER), AT).await?;
    }
    dispatch(
        &e,
        &private(3, MEMBER, &link(&e, CHAT, MEMBER).await?),
        AT + 1,
    )
    .await?;
    dispatch(
        &e,
        &private(4, MEMBER, &link(&e, CHAT2, MEMBER).await?),
        AT + 2,
    )
    .await?;
    let code = challenge_in(&e, CHAT, MEMBER).await?.answer;
    dispatch(&e, &private(5, MEMBER, &code), AT + 3).await?;
    assert_eq!(state_in(&e, CHAT, MEMBER).await?, "released");
    assert_eq!(state_in(&e, CHAT2, MEMBER).await?, "pending");
    assert_eq!(wrongs(MEMBER).await?, (0, 0));
    let code = challenge_in(&e, CHAT2, MEMBER).await?.answer;
    dispatch(&e, &private(6, MEMBER, &code), AT + 4).await?;
    assert_eq!(state_in(&e, CHAT2, MEMBER).await?, "released");
    // A wrong code counts against the picture shown last: following a
    // link again or asking for a new picture makes it that one.
    for (id, chat) in [(10, CHAT), (11, CHAT2)] {
        dispatch(&e, &joined_in(id, chat, OTHER), AT).await?;
    }
    dispatch(
        &e,
        &private(12, OTHER, &link(&e, CHAT, OTHER).await?),
        AT + 1,
    )
    .await?;
    dispatch(
        &e,
        &private(13, OTHER, &link(&e, CHAT2, OTHER).await?),
        AT + 2,
    )
    .await?;
    e.handle(&private(14, OTHER, WRONG), AT + 3).await?;
    assert_eq!(wrongs(OTHER).await?, (0, 1));
    dispatch(
        &e,
        &private(15, OTHER, &link(&e, CHAT, OTHER).await?),
        AT + 4,
    )
    .await?;
    e.handle(&private(16, OTHER, WRONG), AT + 5).await?;
    assert_eq!(wrongs(OTHER).await?, (1, 1));
    let nonce = challenge_in(&e, CHAT2, OTHER).await?.nonce;
    e.handle(&click(17, OTHER, &format!("vr:{CHAT2}:{nonce}")), AT + 6)
        .await?;
    // 乙 locks after nine in all; from then on the wrong ones go to 甲.
    for id in 20..28 {
        e.handle(&private(id, OTHER, WRONG), AT + 7).await?;
    }
    assert_eq!(wrongs(OTHER).await?, (1, 9));
    let effects = e.handle(&private(30, OTHER, WRONG), AT + 8).await?;
    assert_eq!(hints(&effects), ["❌ 答案不正确，请再试一次。"]);
    assert_eq!(wrongs(OTHER).await?, (2, 9));
    let code = challenge_in(&e, CHAT, OTHER).await?.answer;
    dispatch(&e, &private(31, OTHER, &code), AT + 9).await?;
    assert_eq!(state_in(&e, CHAT, OTHER).await?, "released");
    // Only the locked one is left: a code still gets its reminder, other
    // text goes on to the rest of the private chat.
    let effects = e.handle(&private(32, OTHER, "abcd"), AT + 10).await?;
    assert_eq!(
        hints(&effects),
        ["❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。"]
    );
    let effects = e
        .handle(&private(33, OTHER, "hello there"), AT + 10)
        .await?;
    assert!(hints(&effects).is_empty(), "{effects:?}");
    assert!(
        !effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 33)
    );
    assert_eq!(state_in(&e, CHAT2, OTHER).await?, "pending");
    assert_eq!(wrongs(OTHER).await?, (2, 9));
    Ok(())
}

#[tokio::test]
async fn after_leaving_private_text_is_no_longer_taken_as_the_answer() -> Result<()> {
    let (e, _) = setup(captcha()).await?;
    open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    dispatch(&e, &left(5, MEMBER), AT + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "pending", "until the timeout");
    // Nothing intercepts, answers or removes what they type now.
    for (id, text) in [(6, c.answer.as_str()), (7, WRONG), (8, "12")] {
        let effects = e.handle(&private(id, MEMBER, text), AT + 3).await?;
        assert!(hints(&effects).is_empty(), "{text}: {effects:?}");
        assert!(
            !effects
                .iter()
                .any(|x| x.method == "deleteMessage" && x.body["message_id"] == id),
            "{text}"
        );
    }
    let after = challenge(&e, MEMBER).await?;
    assert_eq!((after.attempts, after.wrong_total), (0, 0));
    assert_eq!(state(&e, MEMBER).await?, "pending");
    Ok(())
}

#[tokio::test]
async fn a_custom_time_limit_takes_30_seconds_to_24_hours() -> Result<()> {
    let (e, _) = setup(new_group(json!({"enabled":true}))).await?;
    let field = format!("f:{CHAT}:verification:timeout_seconds");
    // The default 2 minutes is no preset, nor anyone's custom time
    // (整體審查 09-29: it showed ticked as 「自定义（2 分钟）」).
    let page = e
        .handle(&click(0, OWNER, &format!("m:{CHAT}:verification")), AT)
        .await?;
    let page = page.iter().find(|x| x.body["text"].is_string()).unwrap();
    let text = page.body["text"].as_str().unwrap();
    assert!(text.contains("验证时间: 2 分钟（默认）"), "{text}");
    let custom = buttons(page)
        .into_iter()
        .find(|b| b["callback_data"] == field)
        .unwrap();
    let label = custom["text"].as_str().unwrap();
    assert!(
        label.contains("自定义验证时长") && !label.starts_with('✅'),
        "{label}"
    );
    let effects = e.handle(&click(1, OWNER, &field), AT).await?;
    let prompt = effects
        .iter()
        .find_map(|x| x.body["text"].as_str())
        .unwrap()
        .to_owned();
    assert!(prompt.contains("30 秒至 24 小时"), "{prompt}");
    let stored = |e: &Engine| {
        let e = e.clone();
        async move {
            let settings: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
            anyhow::Ok(settings.timeout_seconds)
        }
    };
    // Seconds and units, to the second.
    e.handle(&private(2, OWNER, "1分30秒"), AT).await?;
    assert_eq!(stored(&e).await?, 90);
    let page = e
        .handle(&click(3, OWNER, &format!("m:{CHAT}:verification")), AT)
        .await?;
    let page = page.iter().find(|x| x.body["text"].is_string()).unwrap();
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("验证时间: 1 分钟 30 秒")
    );
    assert!(
        buttons(page)
            .iter()
            .any(|b| b["text"] == "✅ ✏️ 自定义（1 分钟 30 秒）" && b["callback_data"] == field)
    );
    // Outside 30 seconds to 24 hours: refused, the time stays.
    for (id, typed) in [(4, "20"), (5, "25小时"), (6, "24小时1秒")] {
        e.handle(&click(id * 10, OWNER, &field), AT).await?;
        let refused = e
            .handle(&private(id, OWNER, typed), AT)
            .await
            .expect_err(typed);
        assert!(
            gouer::bot::editor::error_text(&refused, "zh-CN").is_some(),
            "{refused:#}"
        );
        assert_eq!(stored(&e).await?, 90, "{typed}");
    }
    assert!(
        auth::Settings {
            timeout_seconds: 29,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    // A whole day, and a member then has that long.
    e.handle(&click(70, OWNER, &field), AT).await?;
    e.handle(&private(7, OWNER, "24小时"), AT).await?;
    assert_eq!(stored(&e).await?, 86_400);
    dispatch(&e, &joined(8, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(c.expires, AT + 86_400);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let notice = &started[1];
    assert_eq!(notice.body["_after_send"]["delete_after"], 86_400);
    assert!(notice.body["text"].as_str().unwrap().contains("24 小時"));
    // Presets still pick 1, 5 or 10 minutes.
    e.handle(
        &click(
            9,
            OWNER,
            &format!("p:{CHAT}:verification:timeout_seconds:300"),
        ),
        AT,
    )
    .await?;
    assert_eq!(stored(&e).await?, 300);
    Ok(())
}

#[tokio::test]
async fn stored_groups_keep_group_verification_and_new_groups_answer_privately() -> Result<()> {
    // 09-29 業主訂正「舊群維持群內、新群私聊」: a group that chose 圖片 before
    // 09-28, with no 驗證位置 stored, reads as 驗證碼 in the group.
    let (e, api) = setup(json!({"enabled":true,"mode":"image","timeout_seconds":300})).await?;
    let settings: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(settings.mode, auth::Mode::Captcha);
    assert_eq!(settings.place, auth::Place::Group);
    let current = settings::current(&e.db, &e.scope(CHAT), "verification").await?;
    assert_eq!(current["mode"], "captcha");
    assert_eq!(current["place"], "group");
    let page = e
        .handle(&click(1, OWNER, &format!("m:{CHAT}:verification")), AT)
        .await?;
    let page = page.iter().find(|x| x.body["text"].is_string()).unwrap();
    assert!(buttons(page).iter().any(|b| b["text"] == "✅ 验证码"));
    assert!(buttons(page).iter().any(|b| b["text"] == "✅ 群内"));
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 验证码（群内选按钮）")
    );
    assert!(!page.body.to_string().contains("图片") && !page.body.to_string().contains(":image"));
    // Its newcomers pick the code in the group, as they did before.
    dispatch(&e, &joined(2, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Captcha, CHAT));
    assert_eq!(c.options.len(), 4);
    assert_eq!(api.sent("sendPhoto", CHAT).len(), 1);
    assert!(
        api.sent("sendMessage", CHAT).is_empty(),
        "no link to follow"
    );
    // A group that chose 數學題 before keeps its sums in the group.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &json!({"enabled":true,"mode":"math","timeout_seconds":120}),
    )
    .await?;
    dispatch(&e, &joined(10, OTHER), AT).await?;
    let sum = challenge(&e, OTHER).await?;
    assert_eq!((sum.mode, sum.destination), (auth::Mode::Math, CHAT));
    // What was stored stays as stored, either way.
    for (place, expected) in [
        ("private", auth::Place::Private),
        ("group", auth::Place::Group),
    ] {
        e.db.put_settings(
            &e.scope(CHAT),
            "verification",
            &json!({"enabled":true,"place":place}),
        )
        .await?;
        let read: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
        assert_eq!(read.place, expected);
        let current = settings::current(&e.db, &e.scope(CHAT), "verification").await?;
        assert_eq!(current["place"], place);
    }
    // A new group (nothing stored): 私聊, and switching verification on keeps
    // it, written out.
    e.bind(CHAT2, OWNER).await?;
    let read: auth::Settings = e.db.settings(&e.scope(CHAT2), "verification").await?;
    assert_eq!(read.place, auth::Place::Private);
    let current = settings::current(&e.db, &e.scope(CHAT2), "verification").await?;
    assert_eq!(current["place"], "private");
    assert_eq!(settings::defaults("verification")?["place"], "private");
    e.handle(
        &click(20, OWNER, &format!("s:{CHAT2}:verification:enabled:true")),
        AT,
    )
    .await?;
    let stored: String =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM settings WHERE tenant=? AND chat_id=? AND module='verification'",
        ))
        .bind(&e.tenant)
        .bind(CHAT2)
        .fetch_one(&e.db.pool)
        .await?;
    let stored: Value = serde_json::from_str(&stored)?;
    assert_eq!(
        (&stored["enabled"], &stored["place"]),
        (&json!(true), &json!("private"))
    );
    dispatch(&e, &joined_in(21, CHAT2, 44), AT).await?;
    let fresh = challenge_in(&e, CHAT2, 44).await?;
    assert_eq!((fresh.mode, fresh.destination), (auth::Mode::Button, 44));
    // The conversion itself: an empty value (a first edit's start) and
    // nothing stored are a new group's; anything else without it is old.
    for (before, after) in [
        (json!(null), json!(null)),
        (json!({}), json!({})),
        (
            json!({"enabled":false}),
            json!({"enabled":false,"place":"group"}),
        ),
        (
            json!({"mode":"image"}),
            json!({"mode":"captcha","place":"group"}),
        ),
        (json!({"place":"private"}), json!({"place":"private"})),
    ] {
        let mut value = before.clone();
        auth::upgrade(&mut value);
        assert_eq!(value, after, "{before}");
    }
    // A challenge stored before 09-28 (圖片: four buttons, the right one's
    // index) still reads and answers as it was, with its buttons in the group.
    let stored = json!({"nonce":"abcdef012345","user":7,
        "destination":CHAT,"join_request":false,"correct":2,"expires":AT + 300,
        "original_permissions":{"can_send_messages":true},"timeout_ban":false});
    let old: auth::Challenge = serde_json::from_value(stored.clone())?;
    assert_eq!(
        (old.mode, old.shown_at, old.wrong_total),
        (auth::Mode::Button, 0, 0)
    );
    sqlx::query(&e.db.sql(
        "INSERT INTO verifications (tenant,chat_id,user_id,body,expires_at,state) VALUES (?,?,?,?,?,'pending')",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(7_i64)
    .bind(stored.to_string())
    .bind(AT + 300)
    .execute(&e.db.pool)
    .await?;
    let scope = e.scope(CHAT);
    assert!(!auth::answer(&e.db, &scope, 7, 7, "abcdef012345", 1, AT + 1).await?);
    assert_eq!(state(&e, 7).await?, "pending");
    assert!(auth::answer(&e.db, &scope, 7, 7, "abcdef012345", 2, AT + 1).await?);
    assert_eq!(state(&e, 7).await?, "passed");
    let (release, _) = job(
        &e,
        &format!("{}:verify-pass:{CHAT}:7:abcdef012345", e.tenant),
    )
    .await?
    .expect("the release");
    assert_eq!(release.method, "restrictChatMember");
    assert_eq!(
        release.body["permissions"],
        json!({"can_send_messages":true})
    );
    assert!(
        job(
            &e,
            &format!("{}:verify-pass-dm:{CHAT}:7:abcdef012345", e.tenant)
        )
        .await?
        .is_none(),
        "nothing to confirm in private"
    );
    Ok(())
}

#[tokio::test]
async fn verification_page_shows_six_modes_and_locks_unavailable_ones() -> Result<()> {
    let (e, _) = setup(new_group(json!({"enabled":true}))).await?;
    let page_in = |language: &'static str| {
        let e = e.clone();
        async move {
            e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
                .await?;
            let effects = e
                .handle(&click(1, OWNER, &format!("m:{CHAT}:verification")), AT)
                .await?;
            anyhow::Ok(
                effects
                    .into_iter()
                    .find(|x| x.body["text"].is_string())
                    .unwrap(),
            )
        }
    };
    let mode_keys = |page: &Effect| -> Vec<String> {
        buttons(page)
            .iter()
            .filter_map(|b| b["callback_data"].as_str())
            .filter(|d| d.starts_with(&format!("s:{CHAT}:verification:mode:")))
            .map(str::to_owned)
            .collect()
    };
    // NuoMi's rows: 按钮｜数学题｜验证码｜语音 (步驟 8 added 语音), then
    // 智慧｜WebApp (步驟 13 and 9): 智慧 locked here (nothing filled in on
    // /ai), WebApp open (`webapp_on`). Six modes: 驗證碼 replaced 圖片.
    for (language, label, row, second, place) in [
        (
            "zh-TW",
            "模式:",
            ["✅ 按鈕", "數學題", "驗證碼", "語音"],
            ["🔒 智慧", "WebApp"],
            "✅ 私聊",
        ),
        (
            "zh-CN",
            "模式:",
            ["✅ 按钮", "数学题", "验证码", "语音"],
            ["🔒 智慧", "WebApp"],
            "✅ 私聊",
        ),
        (
            "en",
            "Mode:",
            ["✅ Button", "Math", "Captcha", "Voice"],
            ["🔒 Smart", "WebApp"],
            "✅ Private",
        ),
    ] {
        let page = page_in(language).await?;
        let rows = page.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .clone();
        // 「模式:」 alone on its row, the modes on the next (NuoMi's layout).
        let at = rows
            .iter()
            .position(|r| r.as_array().unwrap().len() == 1 && r[0]["text"] == label)
            .expect(label);
        let names: Vec<&str> = rows[at + 1]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["text"].as_str().unwrap())
            .collect();
        assert_eq!(names, row, "{language}");
        let next: Vec<&str> = rows[at + 2]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["text"].as_str().unwrap())
            .collect();
        assert_eq!(next, second, "{language}");
        assert_eq!(
            mode_keys(&page),
            ["button", "math", "captcha", "voice", "smart", "webapp"]
                .map(|m| format!("s:{CHAT}:verification:mode:{m}"))
        );
        assert!(buttons(&page).iter().any(|b| b["text"] == place
            && b["callback_data"] == format!("s:{CHAT}:verification:place:private")));
        let text = page.body.to_string();
        assert!(!text.contains('…'), "{language}: {text}");
        assert!(!text.contains(":image"));
        for b in buttons(&page) {
            assert!(b["callback_data"].as_str().unwrap_or("").len() <= 64);
        }
    }
    let page = page_in("zh-CN").await?;
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 按钮（私聊作答）")
    );
    // 群内 is open for every mode built so far (09-29 業主訂正).
    e.handle(
        &click(2, OWNER, &format!("s:{CHAT}:verification:place:group")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 群内"));
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 按钮（群内作答）")
    );
    // A code in the group is picked among buttons; in private it is typed.
    e.handle(
        &click(3, OWNER, &format!("s:{CHAT}:verification:mode:captcha")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 验证码"));
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 群内"));
    // Only 智慧 is locked (the owners' AI is off), never 群内 here.
    assert!(
        buttons(&page)
            .iter()
            .filter(|b| b["text"].as_str().unwrap().contains('🔒'))
            .all(|b| b["text"] == "🔒 智慧")
    );
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 验证码（群内选按钮）")
    );
    e.handle(
        &click(4, OWNER, &format!("s:{CHAT}:verification:place:private")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 私聊"));
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 验证码（私聊作答）")
    );
    e.handle(
        &click(5, OWNER, &format!("s:{CHAT}:verification:place:group")),
        AT,
    )
    .await?;
    let saved: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(
        (saved.mode, saved.place),
        (auth::Mode::Captcha, auth::Place::Group)
    );
    // 语音 likewise: picked among buttons in the group, typed in private.
    e.handle(
        &click(6, OWNER, &format!("s:{CHAT}:verification:mode:voice")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 语音"));
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ 群内"));
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 语音（群内选按钮）")
    );
    e.handle(
        &click(7, OWNER, &format!("s:{CHAT}:verification:place:private")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(
        page.body["text"]
            .as_str()
            .unwrap()
            .contains("模式: 语音（私聊作答）")
    );
    let saved: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(
        (saved.mode, saved.place),
        (auth::Mode::Voice, auth::Place::Private)
    );
    // WebApp, served here: chosen like any other, answered in private only.
    e.handle(
        &click(8, OWNER, &format!("s:{CHAT}:verification:mode:webapp")),
        AT,
    )
    .await?;
    let page = page_in("zh-CN").await?;
    assert!(buttons(&page).iter().any(|b| b["text"] == "✅ WebApp"));
    assert!(buttons(&page).iter().any(|b| b["text"] == "🔒 群内"));
    let text = page.body["text"].as_str().unwrap();
    assert!(text.contains("模式: WebApp（私聊作答）"), "{text}");
    assert!(!text.contains("⚠️"), "{text}");
    let saved: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(saved.mode, auth::Mode::WebApp);
    // Stored by its own key, not snake case's "web_app".
    assert_eq!(
        settings::current(&e.db, &e.scope(CHAT), "verification").await?["mode"],
        "webapp"
    );
    assert_eq!(auth::Mode::from_key("webapp"), Some(auth::Mode::WebApp));
    assert_eq!(auth::Mode::from_key("web_app"), None);
    // The image choice is gone from the settings too; 语音, 智慧 and
    // WebApp are there.
    let module = settings::module("verification")?;
    let mode = module.fields.iter().find(|f| f.key == "mode").unwrap();
    assert!(matches!(
        mode.input,
        settings::Input::Choice(&["button", "math", "captcha", "voice", "smart", "webapp"])
    ));
    assert_eq!(settings::choice_label("smart"), "智慧");
    Ok(())
}

/// The Ogg CRC-32, bit by bit (the bot's own is table-driven).
fn ogg_crc(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}
/// An Ogg stream read page by page, each checked: its pages' header flags
/// and granule positions, and its packets.
struct Ogg {
    flags: Vec<u8>,
    granules: Vec<u64>,
    packets: Vec<Vec<u8>>,
}
fn ogg(bytes: &[u8]) -> Ogg {
    let (mut at, mut serial) = (0, None);
    let mut stream = Ogg {
        flags: vec![],
        granules: vec![],
        packets: vec![],
    };
    let mut partial = vec![];
    while at < bytes.len() {
        assert_eq!(&bytes[at..at + 4], b"OggS", "a page at {at}");
        assert_eq!(bytes[at + 4], 0, "version");
        let word = |from: usize| u32::from_le_bytes(bytes[from..from + 4].try_into().unwrap());
        assert_eq!(*serial.get_or_insert(word(at + 14)), word(at + 14));
        assert_eq!(word(at + 18) as usize, stream.flags.len(), "page sequence");
        let count = usize::from(bytes[at + 26]);
        let lacing = &bytes[at + 27..at + 27 + count];
        let size = 27 + count + lacing.iter().map(|l| usize::from(*l)).sum::<usize>();
        let mut page = bytes[at..at + size].to_vec();
        page[22..26].fill(0);
        assert_eq!(
            ogg_crc(&page),
            word(at + 22),
            "the CRC of page {}",
            stream.flags.len()
        );
        stream.flags.push(bytes[at + 5]);
        stream.granules.push(u64::from_le_bytes(
            bytes[at + 6..at + 14].try_into().unwrap(),
        ));
        let mut body = at + 27 + count;
        for &length in lacing {
            partial.extend_from_slice(&bytes[body..body + usize::from(length)]);
            body += usize::from(length);
            if length < 255 {
                stream.packets.push(std::mem::take(&mut partial));
            }
        }
        at += size;
    }
    assert!(partial.is_empty(), "no packet left open");
    stream
}
/// The audio packets of a clip in assets/voice (`zh/7`, `silence`), as
/// opusenc wrote it.
fn clip(name: &str) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(format!(
        "{}/assets/voice/{name}.opus",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    ogg(&bytes).packets.split_off(2)
}
/// A voice message's bytes: a valid mono Ogg/Opus stream (every page's CRC,
/// OpusHead then OpusTags, granules rising to the samples it holds, BOS on
/// the first page and EOS on the last) that reads out `code` in `folder`'s
/// voice, the digits apart with silence between them. Its length in
/// seconds.
fn spoken(bytes: &[u8], folder: &str, code: &str) -> f64 {
    let stream = ogg(bytes);
    let head = &stream.packets[0];
    assert!(head.starts_with(b"OpusHead"));
    assert_eq!(
        (head.len(), head[8], head[9], head[18]),
        (19, 1, 1, 0),
        "mono"
    );
    let pre_skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
    assert!(stream.packets[1].starts_with(b"OpusTags"));
    assert_eq!(stream.flags[0], 0x02, "BOS");
    assert_eq!(*stream.flags.last().unwrap(), 0x04, "EOS");
    assert!(
        stream.flags[1..stream.flags.len() - 1]
            .iter()
            .all(|f| *f == 0)
    );
    assert_eq!(&stream.granules[..2], [0, 0], "headers");
    assert!(stream.granules[2..].windows(2).all(|w| w[0] < w[1]));
    let audio = &stream.packets[2..];
    let samples: u64 = audio
        .iter()
        .map(|p| u64::from(voice::samples(p).unwrap()))
        .sum();
    assert_eq!(*stream.granules.last().unwrap(), samples);
    let silence = clip("silence");
    let mut at = 0;
    for digit in code.chars() {
        let clip = clip(&format!("{folder}/{digit}"));
        let start = (at..=audio.len().saturating_sub(clip.len()))
            .find(|&i| audio[i..i + clip.len()] == clip[..])
            .unwrap_or_else(|| panic!("{digit} of {code} in {folder}"));
        assert!(start - at >= 10, "at least 0.2 s of silence before {digit}");
        assert!(audio[at..start].iter().all(|p| silence.contains(p)));
        at = start + clip.len();
    }
    assert!(audio[at..].iter().all(|p| silence.contains(p)));
    (samples - pre_skip) as f64 / 48_000.0
}
/// A voice message's recording and stated duration.
fn recording(effect: &Effect) -> (Vec<u8>, u64) {
    assert_eq!(effect.method, "sendVoice");
    assert_eq!(effect.body["_upload"]["field"], "voice");
    assert_eq!(effect.body["_upload"]["filename"], "verify.ogg");
    (
        STANDARD
            .decode(effect.body["_upload"]["base64"].as_str().unwrap())
            .unwrap(),
        effect.body["duration"].as_u64().unwrap(),
    )
}

/// 語音 (步驟 8): the private chat gets one voice message reading the four
/// digits in the member's language, a real Ogg/Opus stream built from the
/// clips; the digits typed back pass.
#[tokio::test]
async fn voice_is_a_valid_ogg_opus_of_the_spoken_digits() -> Result<()> {
    let (e, api) = setup(voice()).await?;
    let question = open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Voice, MEMBER));
    assert_eq!(c.answer.len(), auth::VOICE_DIGITS);
    assert!(c.answer.bytes().all(|b| b.is_ascii_digit()), "{}", c.answer);
    // The group only had the notice with its link.
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendMessage"]);
    assert!(api.sent("sendVoice", CHAT).is_empty());
    // The voice message, in the member's language (简体: 普通話).
    assert_eq!(question.body["chat_id"], MEMBER);
    let caption = question.body["caption"].as_str().unwrap();
    assert!(
        caption.contains("4 位数字")
            && caption.contains("甲群")
            && caption.contains("1 分钟 59 秒"),
        "{caption}"
    );
    let refresh = buttons(&question);
    assert_eq!(refresh.len(), 1);
    assert_eq!(refresh[0]["text"], "🔄 换一段");
    assert_eq!(
        refresh[0]["callback_data"],
        format!("vr:{CHAT}:{}", c.nonce)
    );
    assert!(refresh[0]["callback_data"].as_str().unwrap().len() <= 64);
    assert_eq!(
        question.body["_after_send"]["replace_slot"],
        format!("verify-dm:{CHAT}:{}", c.nonce)
    );
    let (ogg, duration) = recording(&question);
    let seconds = spoken(&ogg, "zh", &c.answer);
    assert!((1.5..=8.0).contains(&seconds), "{seconds} s");
    assert_eq!(duration, seconds.ceil() as u64);
    assert_eq!(api.sent("sendVoice", MEMBER).len(), 1, "sent as a voice");
    // Following the link again plays the very same recording.
    let again = dispatch(
        &e,
        &private(3, MEMBER, &link(&e, CHAT, MEMBER).await?),
        AT + 2,
    )
    .await?;
    let again = again.iter().find(|x| x.method == "sendVoice").unwrap();
    assert!(recording(again).0 == ogg, "the same recording");
    // 🔄 换一段: other digits, their own recording.
    let effects = e
        .handle(&click(4, MEMBER, &format!("vr:{CHAT}:{}", c.nonce)), AT + 3)
        .await?;
    assert_eq!(answer_text(&effects), "已换新。");
    let renewed = challenge(&e, MEMBER).await?;
    assert_ne!(renewed.answer, c.answer);
    assert_eq!(renewed.refreshes, 1);
    let (other, _) = recording(effects.iter().find(|x| x.method == "sendVoice").unwrap());
    spoken(&other, "zh", &renewed.answer);
    // The digits typed back: passed, confirmed in private once released.
    dispatch(&e, &private(5, MEMBER, &renewed.answer), AT + 4).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(
        api.sent("sendMessage", MEMBER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，可以回群聊天了。")
    );
    let passed = audits(&e, "verification_passed").await?;
    assert_eq!(passed.len(), 1);
    assert_eq!(
        (&passed[0]["mode"], &passed[0]["source"]),
        (&json!("voice"), &json!("typed"))
    );
    // An English reader hears English, told in English.
    e.db.set_preferences(&e.tenant, OTHER, "en", "Asia/Shanghai")
        .await?;
    let question = open(&e, OTHER, 10).await?;
    let c = challenge(&e, OTHER).await?;
    let caption = question.body["caption"].as_str().unwrap();
    assert!(caption.contains("4 digits you hear"), "{caption}");
    assert_eq!(buttons(&question)[0]["text"], "🔄 New recording");
    let (ogg, duration) = recording(&question);
    let seconds = spoken(&ogg, "en", &c.answer);
    assert_eq!(duration, seconds.ceil() as u64);
    // A join request hears it at once, in private.
    dispatch(&e, &request(20, 44), AT).await?;
    let asked = queued(&e, &format!("{}:verify-start:{CHAT}:44", e.tenant)).await?;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].body["chat_id"], 44);
    let c = challenge(&e, 44).await?;
    spoken(&recording(&asked[0]).0, "zh", &c.answer);
    Ok(())
}

/// A way to type the digits heard.
type Form = fn(&str) -> String;
/// A digit in full width (１) and as a Chinese numeral (一).
fn wide(digit: char) -> char {
    char::from_u32(digit as u32 + 0xFEE0).unwrap()
}
fn han(digit: char) -> char {
    ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九']
        [digit.to_digit(10).unwrap() as usize]
}

/// The digits heard may be typed spaced, full-width or as Chinese numerals;
/// one digit too many is wrong. Once locked, only something shaped like four
/// digits gets the reminder.
#[tokio::test]
async fn voice_answers_accept_spaces_fullwidth_and_chinese_numerals() -> Result<()> {
    let (e, _) = setup(voice()).await?;
    let forms: [(&str, Form); 4] = [
        ("spaced", |a| {
            a.chars().map(String::from).collect::<Vec<_>>().join(" ")
        }),
        ("full-width", |a| a.chars().map(wide).collect()),
        ("Chinese", |a| a.chars().map(han).collect()),
        // Mixed, 〇 for zero, full-width spaces and words around it.
        ("mixed", |a| {
            let mut out = String::from("答案：");
            for (i, c) in a.chars().enumerate() {
                out.push(match (i % 3, c) {
                    (_, '0') => '〇',
                    (0, c) => c,
                    (1, c) => wide(c),
                    (_, c) => han(c),
                });
                out.push('\u{3000}');
            }
            out
        }),
    ];
    for (n, (name, form)) in forms.iter().enumerate() {
        let user = 100 + n as i64;
        let id = 10 * (n as i64 + 1);
        open(&e, user, id).await?;
        let c = challenge(&e, user).await?;
        // One digit too many: wrong, counted.
        let effects = e
            .handle(&private(id + 2, user, &format!("{}7", c.answer)), AT + 2)
            .await?;
        assert_eq!(hints(&effects).len(), 1, "{name}");
        assert_eq!(challenge(&e, user).await?.attempts, 1, "{name}");
        // The form: passed.
        let typed = form(&c.answer);
        dispatch(&e, &private(id + 3, user, &typed), AT + 3).await?;
        assert_eq!(state(&e, user).await?, "released", "{name}: {typed}");
    }
    // Nine wrong: locked. Four digits get the reminder; other text goes on
    // to the rest of the private chat.
    open(&e, MEMBER, 60).await?;
    // Every digit one off the current code's: never right.
    let off = |code: &str| -> String {
        code.chars()
            .map(|d| char::from_digit((d.to_digit(10).unwrap() + 1) % 10, 10).unwrap())
            .collect()
    };
    for id in 70..79 {
        let now = challenge(&e, MEMBER).await?;
        e.handle(&private(id, MEMBER, &off(&now.answer)), AT + 4)
            .await?;
    }
    let locked = challenge(&e, MEMBER).await?;
    assert_eq!(locked.wrong_total, auth::MAX_WRONG);
    let effects = e
        .handle(&private(80, MEMBER, &locked.answer), AT + 5)
        .await?;
    assert_eq!(
        hints(&effects),
        ["❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。"]
    );
    let effects = e.handle(&private(81, MEMBER, "一二三四"), AT + 5).await?;
    assert_eq!(hints(&effects).len(), 1);
    let effects = e.handle(&private(82, MEMBER, "1 2 3 4"), AT + 5).await?;
    assert_eq!(hints(&effects).len(), 1);
    // A sentence with four digits in it is not an answer: no reminder, and
    // the message is left alone.
    for (id, text) in [
        (83, "hello there"),
        (84, "我2024年加入"),
        (85, "为什么一直锁定？我一共才错了三四次"),
        (86, "3600秒"),
    ] {
        let effects = e.handle(&private(id, MEMBER, text), AT + 5).await?;
        assert!(hints(&effects).is_empty(), "{text}: {effects:?}");
        assert!(
            !effects
                .iter()
                .any(|x| x.method == "deleteMessage" && x.body["message_id"] == id),
            "{text}: {effects:?}"
        );
    }
    assert_eq!(state(&e, MEMBER).await?, "pending");
    Ok(())
}

/// A member whose privacy settings take voice messages from no one (Telegram
/// Premium) makes the platform refuse the recording (400
/// VOICE_MESSAGES_FORBIDDEN): the same recording goes again, once, as a file
/// with the same words and 🔄, in the voice's place; the digits typed back
/// pass. A new recording (🔄) and a join request's go the same way.
#[tokio::test]
async fn a_refused_voice_message_goes_again_as_a_file() -> Result<()> {
    let (e, api) = setup(voice()).await?;
    api.refuse_voice.store(true, Ordering::SeqCst);
    let question = open(&e, MEMBER, 1).await?;
    let c = challenge(&e, MEMBER).await?;
    let (ogg, _) = recording(&question);
    assert_eq!(api.sent("sendVoice", MEMBER).len(), 1, "tried as a voice");
    let files = api.sent("sendDocument", MEMBER);
    assert_eq!(files.len(), 1, "then once as a file");
    assert_eq!(files[0]["caption"], question.body["caption"]);
    assert_eq!(files[0]["reply_markup"], question.body["reply_markup"]);
    assert_eq!(files[0]["disable_content_type_detection"], true);
    assert!(files[0].get("duration").is_none(), "{}", files[0]);
    let file = |n: usize| -> Upload {
        api.uploads
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.0 == "sendDocument")
            .nth(n)
            .cloned()
            .expect("the file")
    };
    let (_, field, name, bytes) = file(0);
    assert_eq!((field.as_str(), name.as_str()), ("document", "verify.ogg"));
    assert!(bytes == ogg, "the same recording");
    // The file holds the question's slot, to go when time is up or replaced.
    let (chat, _) = slot(&e, &format!("verify-dm:{CHAT}:{}", c.nonce))
        .await?
        .expect("the file is kept");
    assert_eq!(chat, MEMBER);
    // 🔄 换一段: the new recording goes as a file too.
    let effects = dispatch(
        &e,
        &click(4, MEMBER, &format!("vr:{CHAT}:{}", c.nonce)),
        AT + 3,
    )
    .await?;
    assert_eq!(answer_text(&effects), "已换新。");
    let renewed = challenge(&e, MEMBER).await?;
    assert_eq!(api.sent("sendDocument", MEMBER).len(), 2);
    spoken(&file(1).3, "zh", &renewed.answer);
    // The digits typed back: passed.
    dispatch(&e, &private(5, MEMBER, &renewed.answer), AT + 4).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    // A join request's recording, refused, comes as a file at once.
    dispatch(&e, &request(20, 44), AT).await?;
    assert_eq!(api.sent("sendVoice", 44).len(), 1);
    assert_eq!(api.sent("sendDocument", 44).len(), 1);
    spoken(&file(2).3, "zh", &challenge(&e, 44).await?.answer);
    Ok(())
}

/// 語音 in the group (09-29 業主訂正「語音在群內改成聽語音選 4 個按鈕」): the
/// recording in the group, in the group's language, with four sets of
/// digits to pick from, as many picks as the time allows.
#[tokio::test]
async fn voice_in_the_group_plays_the_digits_with_four_choices() -> Result<()> {
    let (e, api) = setup(new_group(
        json!({"enabled":true,"mode":"voice","place":"group"}),
    ))
    .await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.mode, c.destination, c.shown_at),
        (auth::Mode::Voice, CHAT, 0)
    );
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendVoice"]);
    let question = &started[1];
    assert_eq!(question.body["chat_id"], CHAT);
    // The deployment's language (繁體 here): 普通話.
    // The caption names its member too (10-04).
    assert_eq!(
        question.body["caption"],
        format!("<a href=\"tg://user?id={MEMBER}\">New</a> 請聽語音，選出你聽到的數字。")
    );
    assert_eq!(question.body["parse_mode"], "HTML");
    let (ogg, duration) = recording(question);
    let seconds = spoken(&ogg, "zh", &c.answer);
    assert_eq!(duration, seconds.ceil() as u64);
    let keys = buttons(question);
    assert_eq!(keys.len(), 4);
    let labels: std::collections::HashSet<&str> =
        keys.iter().map(|k| k["text"].as_str().unwrap()).collect();
    assert_eq!(labels.len(), 4, "four different sets of digits");
    assert!(
        labels
            .iter()
            .all(|l| { l.len() == auth::VOICE_DIGITS && l.bytes().all(|b| b.is_ascii_digit()) })
    );
    assert_eq!(keys[c.correct]["text"], c.answer.as_str());
    for (i, key) in keys.iter().enumerate() {
        let data = key["callback_data"].as_str().unwrap();
        assert_eq!(data, format!("v:{CHAT}:{MEMBER}:{}:{i}", c.nonce));
        assert!(data.len() <= 64);
    }
    let (_, slot_message) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .expect("the question is kept");
    assert!(api.sent("sendVoice", MEMBER).is_empty());
    // A wrong pick: only an alert, again and again; typing the digits in
    // private does nothing.
    let wrong = (c.correct + 1) % 4;
    for id in 10..14 {
        let effects = dispatch(
            &e,
            &click_in_group(
                id,
                MEMBER,
                &format!("v:{CHAT}:{MEMBER}:{}:{wrong}", c.nonce),
            ),
            AT + 1,
        )
        .await?;
        assert_eq!(answer_text(&effects), "答案不正确，请重试。");
    }
    assert!(
        e.handle(&private(20, MEMBER, &c.answer), AT + 2)
            .await?
            .is_empty()
    );
    assert_eq!(challenge(&e, MEMBER).await?.wrong_total, 0);
    // The right pick: released, the recording removed, nothing in private.
    let right = keys[c.correct]["callback_data"].as_str().unwrap();
    let effects = dispatch(&e, &click_in_group(30, MEMBER, right), AT + 3).await?;
    assert_eq!(answer_text(&effects), "验证成功。");
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(api.deleted(CHAT).contains(&slot_message));
    assert!(api.sent("sendMessage", MEMBER).is_empty());
    // Without the bot's @name (no private chat), a private group's 語音 is
    // asked the same way in the group.
    let (e, _) = setup_named("", voice()).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Voice, CHAT));
    assert_eq!(c.options.len(), 4);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(started[1].method, "sendVoice");
    let fallback = audits(&e, "verification_mode_fallback").await?;
    assert_eq!(
        (&fallback[0]["from"], &fallback[0]["to"]),
        (&json!("voice"), &json!("voice"))
    );
    Ok(())
}

/// HMAC-SHA256 (RFC 2104) written apart from the bot's, to sign the pages'
/// data as Telegram does.
fn telegram_hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut padded = if key.len() > 64 {
        Sha256::digest(key).to_vec()
    } else {
        key.to_vec()
    };
    padded.resize(64, 0);
    let pad = |with: u8| padded.iter().map(|b| b ^ with).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(data)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}
/// Telegram.WebApp.initData of `user`'s page, signed at `at` under the key
/// of this bot's token: the fields Telegram sends (`signature` among them,
/// and a Direct Link's `start_param`) as sorted `name=value` lines, signed,
/// `hash` added; url-encoded.
fn init_data(user: i64, at: i64, start_param: Option<&str>) -> String {
    let mut fields = vec![
        ("auth_date".to_owned(), at.to_string()),
        ("query_id".to_owned(), "AAHdF6IQAAAAAN0XohDhrOrc".to_owned()),
        (
            "signature".to_owned(),
            "6fbdaab833d39f54518bd5c3eb3f511d035e68cb".to_owned(),
        ),
        (
            "user".to_owned(),
            json!({"id":user,"first_name":"New Member","language_code":"zh-hans"}).to_string(),
        ),
    ];
    if let Some(param) = start_param {
        fields.push(("start_param".to_owned(), param.to_owned()));
    }
    fields.sort();
    let check: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let key = telegram_hmac(b"WebAppData", TOKEN.as_bytes());
    let hash: String = telegram_hmac(&key, check.join("\n").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut encoded = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in &fields {
        encoded.append_pair(name, value);
    }
    encoded.append_pair("hash", &hash);
    encoded.finish()
}
/// `data` with the last digit of its hash changed.
fn misspelt(data: &str) -> String {
    let mut forged = data.to_owned();
    let last = forged.pop().unwrap();
    forged.push(if last == '0' { '1' } else { '0' });
    forged
}

#[tokio::test]
async fn webapp_passes_only_with_telegram_signed_init_data() -> Result<()> {
    let (e, api) = setup(new_group(json!({"enabled":true,"mode":"webapp"}))).await?;
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.mode, c.destination, c.shown_at),
        (auth::Mode::WebApp, MEMBER, 0)
    );
    // In the group: muted, and a notice whose button opens the page at once
    // (the Mini App's short name is set); nothing to answer there.
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendMessage"]);
    let links = buttons(&started[1]);
    assert_eq!(links.len(), 1);
    assert_eq!(
        links[0]["url"],
        format!(
            "https://t.me/test_bot/{SHORT}?startapp=v_{CHAT}_{}",
            c.nonce
        )
    );
    let text = started[1].body["text"].as_str().unwrap();
    assert!(
        text.contains("點下方按鈕完成驗證") && !text.contains("私聊"),
        "{text}"
    );
    let (_, gate) = slot(&e, &format!("verify:{CHAT}:{}", c.nonce))
        .await?
        .expect("the notice is kept");
    // Followed to the private chat all the same (/start v_…): the page's
    // button, in the member's language, and nothing to renew.
    let effects = dispatch(
        &e,
        &private(2, MEMBER, &link(&e, CHAT, MEMBER).await?),
        AT + 1,
    )
    .await?;
    let question = effects
        .iter()
        .find(|x| x.method == "sendMessage" && x.body["reply_markup"].is_object())
        .expect("the page's button");
    assert_eq!(question.body["chat_id"], MEMBER);
    let text = question.body["text"].as_str().unwrap();
    assert!(
        text.contains("甲群") && text.contains("在打开的页面完成验证"),
        "{text}"
    );
    let open = buttons(question);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["text"], "🔐 打开验证");
    assert_eq!(
        open[0]["web_app"]["url"],
        format!("{WEBAPP_URL}/webapp/verify?c={CHAT}&n={}&l=zh-CN", c.nonce)
    );
    assert!(!question.body.to_string().contains("vr:"));
    assert_eq!(
        question.body["_after_send"]["replace_slot"],
        format!("verify-dm:{CHAT}:{}", c.nonce)
    );
    assert_eq!(challenge(&e, MEMBER).await?.shown_at, AT + 1);
    let (_, shown) = slot(&e, &format!("verify-dm:{CHAT}:{}", c.nonce))
        .await?
        .expect("the private question is kept");
    // A button's answer made up for it passes nothing.
    assert!(
        !auth::answer(
            &e.db,
            &e.scope(CHAT),
            MEMBER,
            MEMBER,
            &c.nonce,
            c.correct,
            AT + 2
        )
        .await?
    );
    // Refused, and the challenge waits on: changed after Telegram signed it
    // (another member's id), a hash that is not the signature, signed over
    // an hour before, another member's own (nothing of theirs waits),
    // another challenge, or none named at all.
    let chat = CHAT.to_string();
    let good = init_data(MEMBER, AT + 2, None);
    let tampered = good.replace(
        &format!("%22id%22%3A{MEMBER}"),
        &format!("%22id%22%3A{OTHER}"),
    );
    assert_ne!(tampered, good);
    let forged = misspelt(&good);
    let old = init_data(MEMBER, AT + 2 - webapp::INIT_DATA_MAX_AGE - 1, None);
    let others = init_data(OTHER, AT + 2, None);
    let cases: [(&str, &str, &str, Outcome); 7] = [
        (&tampered, &chat, &c.nonce, Outcome::Invalid),
        (&forged, &chat, &c.nonce, Outcome::Invalid),
        (&old, &chat, &c.nonce, Outcome::Invalid),
        (&others, &chat, &c.nonce, Outcome::Expired),
        (&good, &chat, "0123456789ab", Outcome::Expired),
        (&good, "", "", Outcome::Mismatch),
        (&good, "not-a-group", &c.nonce, Outcome::Mismatch),
    ];
    for (data, chat, nonce, refused) in cases {
        assert_eq!(
            webapp::respond(&e, data, chat, nonce, AT + 2).await,
            refused,
            "{nonce}"
        );
        assert_eq!(state(&e, MEMBER).await?, "pending");
    }
    let pass = format!("{}:verify-pass:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce);
    assert!(job(&e, &pass).await?.is_none());
    // The member's own, as Telegram signed it: passed, as any mode passes.
    assert_eq!(
        webapp::respond(&e, &good, &chat, &c.nonce, AT + 2).await,
        Outcome::Passed
    );
    assert_eq!(state(&e, MEMBER).await?, "passed");
    let (release, _) = job(&e, &pass).await?.expect("the release");
    assert_eq!(release.method, "restrictChatMember");
    assert_eq!(
        release.body["permissions"],
        serde_json::from_str::<Value>(PERMISSIONS)?
    );
    let (notice, parent) = job(
        &e,
        &format!("{}:verify-pass-dm:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce),
    )
    .await?
    .expect("the private confirmation");
    assert_eq!(parent, pass);
    assert_eq!(notice.body["text"], "✅ 验证通过，可以回群聊天了。");
    assert_eq!(
        audits(&e, "verification_passed").await?,
        [json!({"mode":"webapp","source":"webapp"})]
    );
    // Once: the same page again (the reply to the first lost on the way,
    // 審查 09-29) is told it passed, and nothing is released or recorded
    // twice.
    let sends = queued(&e, &format!("{}:verify-pass", e.tenant))
        .await?
        .len();
    assert_eq!(
        webapp::respond(&e, &good, &chat, &c.nonce, AT + 3).await,
        Outcome::Passed
    );
    assert_eq!(
        queued(&e, &format!("{}:verify-pass", e.tenant))
            .await?
            .len(),
        sends
    );
    assert_eq!(audits(&e, "verification_passed").await?.len(), 1);
    pump(&e, AT + 3).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(api.deleted(CHAT).contains(&gate), "the group's notice goes");
    assert!(api.deleted(MEMBER).contains(&shown), "the question goes");
    assert!(
        api.sent("sendMessage", MEMBER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，可以回群聊天了。")
    );
    // A join request: the page's button in private at once, nothing in the
    // group; passed, the request is approved.
    dispatch(&e, &request(5, OTHER), AT).await?;
    let r = challenge(&e, OTHER).await?;
    assert!(r.join_request && r.mode == auth::Mode::WebApp);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{OTHER}", e.tenant)).await?;
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].body["chat_id"], OTHER);
    assert_eq!(
        buttons(&started[0])[0]["web_app"]["url"],
        format!("{WEBAPP_URL}/webapp/verify?c={CHAT}&n={}&l=zh-CN", r.nonce)
    );
    // Not by another mode's means.
    assert_eq!(
        auth::pass(
            &e.db,
            &e.scope(CHAT),
            OTHER,
            &r.nonce,
            auth::Mode::Button,
            "webapp",
            "zh-CN",
            AT + 4
        )
        .await?,
        auth::Passing::Not
    );
    // Its answer cut short once the pass was stored (5 seconds up, or the
    // connection gone; 審查 09-29): the release and its record went
    // together, and the page's answer sent again says it passed.
    assert_eq!(
        auth::pass(
            &e.db,
            &e.scope(CHAT),
            OTHER,
            &r.nonce,
            auth::Mode::WebApp,
            "webapp",
            "zh-CN",
            AT + 4
        )
        .await?,
        auth::Passing::Now
    );
    assert_eq!(audits(&e, "verification_passed").await?.len(), 2);
    assert_eq!(
        webapp::respond(&e, &init_data(OTHER, AT + 4, None), &chat, &r.nonce, AT + 4).await,
        Outcome::Passed
    );
    assert_eq!(audits(&e, "verification_passed").await?.len(), 2);
    pump(&e, AT + 4).await?;
    assert_eq!(api.sent("approveChatJoinRequest", CHAT).len(), 1);
    assert!(
        api.sent("sendMessage", OTHER)
            .iter()
            .any(|b| b["text"] == "✅ 验证通过，已批准你的入群申请。")
    );
    Ok(())
}

#[tokio::test]
async fn webapp_page_and_endpoint_answer_over_http() -> Result<()> {
    // Answers are judged when they arrive, on this host's clock.
    let now = gouer::db::now();
    let (e, api) = setup(new_group(json!({"enabled":true,"mode":"webapp"}))).await?;
    dispatch(&e, &joined(1, MEMBER), now).await?;
    let c = challenge(&e, MEMBER).await?;
    // WEBAPP_SHORT_NAME is set: the group's button opens the Mini App at once.
    let start = format!("v_{CHAT}_{}", c.nonce);
    let notice = api.sent("sendMessage", CHAT);
    assert_eq!(notice.len(), 1);
    assert_eq!(
        notice[0]["reply_markup"]["inline_keyboard"][0][0]["url"],
        format!("https://t.me/test_bot/{SHORT}?startapp={start}")
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}{}", listener.local_addr()?, webapp::PAGE_PATH);
    let wake = Arc::new(tokio::sync::Notify::new());
    let router = webapp::router(e.clone(), wake.clone());
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let client = reqwest::Client::builder().no_proxy().build()?;
    // A sender that never finishes its answer is told busy once the time
    // allowed is up, holding nothing meanwhile (審查 09-29).
    let slow = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(
                format!(
                    "POST {} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{\"init",
                    webapp::PAGE_PATH
                )
                .as_bytes(),
            )
            .await?;
        let started = std::time::Instant::now();
        let mut head = [0u8; 64];
        let read = stream.read(&mut head).await?;
        anyhow::Ok((
            String::from_utf8_lossy(&head[..read]).into_owned(),
            started.elapsed(),
        ))
    });
    // The page: Telegram's script and its own, a strict policy, never
    // cached, its words in the three languages.
    let page = client.get(&base).send().await?;
    assert_eq!(page.status(), 200);
    let header = |name: &str| page.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "text/html; charset=utf-8");
    assert_eq!(header("cache-control"), "no-store");
    let policy = header("content-security-policy");
    for part in [
        "default-src 'none'",
        "script-src 'self' https://telegram.org",
        "connect-src 'self'",
        "base-uri 'none'",
    ] {
        assert!(policy.contains(part), "{policy}");
    }
    let html = page.text().await?;
    assert!(
        html.contains(r#"<script src="https://telegram.org/js/telegram-web-app.js"></script>"#)
    );
    assert!(html.contains(r#"<script src="verify.js"></script>"#));
    for words in [
        "按住驗證",
        "按住验证",
        "Hold to verify",
        "请在 Telegram 里打开这个页面。",
    ] {
        assert!(html.contains(words), "{words}");
    }
    assert!(!html.contains("{{"), "every placeholder filled");
    let script = client.get(format!("{base}.js")).send().await?;
    assert_eq!(script.status(), 200);
    assert!(
        script.headers()["content-type"]
            .to_str()?
            .contains("javascript")
    );
    assert!(script.text().await?.contains("initData"));
    // More than 8 KB is refused before it is read.
    let large = client
        .post(&base)
        .json(&json!({"init_data":"a".repeat(9000),"chat":"","nonce":""}))
        .send()
        .await?;
    assert_eq!(large.status(), 413);
    // Not Telegram's signature: refused, nothing changes.
    let good = init_data(MEMBER, now, Some(&start));
    let refused = client
        .post(&base)
        .json(&json!({"init_data":misspelt(&good),"chat":"","nonce":""}))
        .send()
        .await?;
    assert_eq!(refused.status(), 403);
    assert_eq!(
        refused.json::<Value>().await?,
        json!({"ok":false,"code":"invalid"})
    );
    assert_eq!(state(&e, MEMBER).await?, "pending");
    // Opened from the group's button: the signed start parameter names the
    // challenge, the page's address names none.
    let passed = client
        .post(&base)
        .json(&json!({"init_data":good,"chat":"","nonce":""}))
        .send()
        .await?;
    assert_eq!(passed.status(), 200);
    assert_eq!(
        passed.json::<Value>().await?,
        json!({"ok":true,"code":"ok"})
    );
    assert_eq!(state(&e, MEMBER).await?, "passed");
    let answered = std::time::Instant::now();
    // The job runner is woken for the release.
    tokio::time::timeout(std::time::Duration::from_secs(1), wake.notified()).await?;
    // One member's answers are judged a second apart: sent again at once,
    // it is turned away as busy before reaching the database.
    let paced = client
        .post(&base)
        .json(&json!({"init_data":good,"chat":"","nonce":""}))
        .send()
        .await?;
    assert!(answered.elapsed().as_millis() < webapp::ANSWER_GAP_MS as u128);
    assert_eq!(paced.status(), 503);
    assert_eq!(
        paced.json::<Value>().await?,
        json!({"ok":false,"code":"busy"})
    );
    // The private chat never showed it: nothing to confirm there.
    assert!(
        job(
            &e,
            &format!("{}:verify-pass-dm:{CHAT}:{MEMBER}:{}", e.tenant, c.nonce)
        )
        .await?
        .is_none()
    );
    pump(&e, gouer::db::now() + 5).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(api.sent("sendMessage", MEMBER).is_empty());
    // Once only: sent again later (its reply lost), it is told it passed,
    // and nothing is recorded twice.
    tokio::time::sleep(std::time::Duration::from_millis(
        webapp::ANSWER_GAP_MS as u64 + 50,
    ))
    .await;
    let again = client
        .post(&base)
        .json(&json!({"init_data":good,"chat":"","nonce":""}))
        .send()
        .await?;
    assert_eq!(again.status(), 200);
    assert_eq!(again.json::<Value>().await?, json!({"ok":true,"code":"ok"}));
    assert_eq!(audits(&e, "verification_passed").await?.len(), 1);
    let (head, waited) = slow.await??;
    assert!(head.starts_with("HTTP/1.1 503"), "{head}");
    assert!(
        waited + std::time::Duration::from_millis(500) >= webapp::ANSWER_TIMEOUT,
        "{waited:?}"
    );
    server.abort();
    Ok(())
}

/// 智慧 (步驟 13) is chosen only while the owners' AI service is ready: until
/// then it shows 🔒 and a click says why, as AI 審核 does; once chosen it is
/// answered in private, stored as "smart", and should the owners switch AI
/// off afterwards the page warns that newcomers get a sum.
#[tokio::test]
async fn smart_mode_needs_the_ai_switch_to_be_chosen() -> Result<()> {
    let judge = Arc::new(Judge::default());
    let (e, _) = setup_ai(new_group(json!({"enabled":true})), judge.clone()).await?;
    let page = |id: i64| {
        let e = e.clone();
        async move {
            let effects = e
                .handle(&click(id, OWNER, &format!("m:{CHAT}:verification")), AT)
                .await?;
            anyhow::Ok(
                effects
                    .into_iter()
                    .find(|x| x.body["text"].is_string())
                    .unwrap(),
            )
        }
    };
    let choose = format!("s:{CHAT}:verification:mode:smart");
    assert!(choose.len() <= 64);
    let refused = "AI 功能尚未开启：请业主先在私聊发 /ai 填入 API 并开启总开关。";
    // Nothing filled in on /ai: locked, and choosing it is refused.
    let shown = page(1).await?;
    let locked: Vec<Value> = buttons(&shown)
        .into_iter()
        .filter(|b| b["callback_data"] == choose)
        .collect();
    assert_eq!(locked.len(), 1);
    assert_eq!(locked[0]["text"], "🔒 智慧");
    let said = refusal(&e, &click(2, OWNER, &choose)).await;
    assert!(said.contains(refused), "{said}");
    let scope = e.scope(CHAT);
    let current = || settings::current(&e.db, &scope, "verification");
    assert_eq!(current().await?["mode"], "button");
    // Filled in but switched off: the same.
    ai_switch(&e, false).await?;
    assert!(
        buttons(&page(3).await?)
            .iter()
            .any(|b| b["text"] == "🔒 智慧")
    );
    let said = refusal(&e, &click(4, OWNER, &choose)).await;
    assert!(said.contains(refused), "{said}");
    assert_eq!(current().await?["mode"], "button");
    // Switched on: open, and chosen like any other; answered in private.
    ai_switch(&e, true).await?;
    let shown = page(5).await?;
    assert!(
        buttons(&shown)
            .iter()
            .any(|b| b["text"] == "智慧" && b["callback_data"] == choose)
    );
    e.handle(&click(6, OWNER, &choose), AT).await?;
    let shown = page(7).await?;
    assert!(buttons(&shown).iter().any(|b| b["text"] == "✅ 智慧"));
    assert!(buttons(&shown).iter().any(|b| b["text"] == "✅ 私聊"));
    assert!(buttons(&shown).iter().any(|b| b["text"] == "🔒 群内"));
    let text = shown.body["text"].as_str().unwrap();
    assert!(text.contains("模式: 智慧（私聊作答）"), "{text}");
    assert!(!text.contains("⚠️"), "{text}");
    // Stored by its own key.
    assert_eq!(current().await?["mode"], "smart");
    assert_eq!(auth::Mode::from_key("smart"), Some(auth::Mode::Smart));
    assert_eq!(auth::Mode::Smart.key(), "smart");
    assert!(auth::Mode::Smart.private_only());
    let saved: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
    assert_eq!(saved.mode, auth::Mode::Smart);
    // Switched off afterwards: the choice stays, locked, with a warning.
    ai_switch(&e, false).await?;
    let shown = page(8).await?;
    assert!(buttons(&shown).iter().any(|b| b["text"] == "✅ 🔒 智慧"));
    let text = shown.body["text"].as_str().unwrap();
    assert!(
        text.contains("模式: 智慧（私聊作答）")
            && text.contains("⚠️ 智慧模式需要业主在 /ai 开启 AI，目前改用数学题。"),
        "{text}"
    );
    assert_eq!(current().await?["mode"], "smart");
    // Nothing was judged.
    assert!(judge.asked().is_empty());
    Ok(())
}

/// A 智慧 question comes from the bank in the member's language; a standard
/// answer passes at once without the AI, and other words go to the AI judge
/// (a `verify_judge` job beside the lanes), whose right verdict passes and
/// wrong one counts as a wrong answer; the same answer to the same question
/// is judged once.
#[tokio::test]
async fn smart_answers_pass_locally_or_by_the_ai_judge() -> Result<()> {
    const THIRD: i64 = 44;
    let judge = Arc::new(Judge::default());
    let (e, api) = setup_ai(smart_mode(), judge.clone()).await?;
    ai_switch(&e, true).await?;
    let third: gouer::model::User = serde_json::from_value(json!({"id":THIRD,"first_name":"P"}))?;
    e.db.save_user(&e.tenant, &third).await?;
    e.db.set_preferences(&e.tenant, THIRD, "zh-CN", "Asia/Shanghai")
        .await?;
    // Joined: muted, and a notice in the group linking to the private chat.
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.mode, c.destination, c.shown_at),
        (auth::Mode::Smart, MEMBER, 0)
    );
    let asked = smart::question(&c.question);
    assert_eq!(asked.id, c.question, "a question of the bank");
    assert!(c.answer.is_empty() && c.options.is_empty());
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, ["restrictChatMember", "sendMessage"]);
    assert_eq!(
        buttons(&started[1])[0]["url"],
        format!("https://t.me/test_bot?start=v_{CHAT}_{}", c.nonce)
    );
    assert!(audits(&e, "verification_mode_fallback").await?.is_empty());
    // The link: the question in the member's language, with 🔄 换一题.
    let effects = dispatch(
        &e,
        &private(2, MEMBER, &format!("/start v_{CHAT}_{}", c.nonce)),
        AT + 1,
    )
    .await?;
    let question = effects
        .iter()
        .find(|x| x.method == "sendMessage" && x.body["chat_id"] == MEMBER)
        .expect("the question");
    let text = question.body["text"].as_str().unwrap();
    assert!(
        text.contains("「甲群」入群验证")
            && text.contains("直接回复这道题")
            && text.contains(&format!("❓ {}", asked.text("zh-CN"))),
        "{text}"
    );
    let refresh = buttons(question);
    assert_eq!(refresh.len(), 1);
    assert_eq!(refresh[0]["text"], "🔄 换一题");
    assert_eq!(
        refresh[0]["callback_data"],
        format!("vr:{CHAT}:{}", c.nonce)
    );
    assert!(refresh[0]["callback_data"].as_str().unwrap().len() <= 64);
    assert_eq!(
        question.body["_after_send"]["replace_slot"],
        format!("verify-dm:{CHAT}:{}", c.nonce)
    );
    // A standard answer, spaced: passed at once, the AI never asked.
    let effects = e
        .handle(
            &private(3, MEMBER, &format!(" {} ", asked.answers[0])),
            AT + 2,
        )
        .await?;
    assert!(hints(&effects).is_empty(), "{effects:?}");
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 3)
    );
    assert_eq!(state(&e, MEMBER).await?, "passed");
    assert!(judge.asked().is_empty());
    assert!(judge_jobs(&e).await?.is_empty());
    assert_eq!(
        audits(&e, "verification_passed").await?,
        [json!({"mode":"smart","source":"smart_local"})]
    );
    pump(&e, AT + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(told(&api, MEMBER).contains(&"✅ 验证通过，可以回群聊天了。".to_owned()));
    // Another newcomer answers in other words: the AI judges, beside the
    // lanes, and finds it right.
    dispatch(&e, &joined(10, OTHER), AT).await?;
    ask(&e, OTHER, "months").await?;
    dispatch(
        &e,
        &private(11, OTHER, &link(&e, CHAT, OTHER).await?),
        AT + 1,
    )
    .await?;
    let effects = e.handle(&private(12, OTHER, "十二个月"), AT + 2).await?;
    assert_eq!(hints(&effects), ["⏳ 正在判断你的回答…"]);
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 12)
    );
    let waiting = challenge(&e, OTHER).await?;
    assert_eq!(
        (waiting.judging, waiting.judged, waiting.attempts),
        (AT + 2, 1, 0)
    );
    assert_eq!(state(&e, OTHER).await?, "pending");
    let job = format!("{}:vjudge:{CHAT}:{OTHER}:{}:1", e.tenant, waiting.nonce);
    assert!(job.len() <= 128);
    assert_eq!(
        judge_jobs(&e).await?,
        [(job.clone(), "pending".to_owned(), String::new())]
    );
    assert!(runtime::off_lane(smart::KIND));
    pump(&e, AT + 3).await?;
    assert_eq!(
        judge.asked(),
        [(
            "一年有几个月？".to_owned(),
            "12 / 十二 / twelve".to_owned(),
            "十二个月".to_owned()
        )]
    );
    assert_eq!(state(&e, OTHER).await?, "released");
    assert_eq!(judge_jobs(&e).await?[0].1, "done");
    let passed = audits(&e, "verification_passed").await?;
    assert!(passed.contains(&json!({"mode":"smart","source":"smart_ai"})));
    let pass = format!("{}:verify-pass:{CHAT}:{OTHER}:{}", e.tenant, waiting.nonce);
    let (release, _) = self::job(&e, &pass).await?.expect("the release");
    assert_eq!(release.method, "restrictChatMember");
    assert!(told(&api, OTHER).contains(&"✅ 验证通过，可以回群聊天了。".to_owned()));
    // A third: the judge finds it wrong, which counts; the same answer
    // again is judged from the cache, not asked again.
    dispatch(&e, &joined(20, THIRD), AT).await?;
    ask(&e, THIRD, "months").await?;
    dispatch(
        &e,
        &private(21, THIRD, &link(&e, CHAT, THIRD).await?),
        AT + 1,
    )
    .await?;
    for n in 1..=2 {
        let effects = e.handle(&private(30 + n, THIRD, "不知道"), AT + 2).await?;
        assert_eq!(hints(&effects), ["⏳ 正在判断你的回答…"]);
        pump(&e, AT + 2).await?;
        let c = challenge(&e, THIRD).await?;
        assert_eq!(
            (c.attempts, c.wrong_total, c.judging, c.judged),
            (n, n, 0, n)
        );
        assert_eq!(c.question, "months");
        assert_eq!(
            told(&api, THIRD).last().map(String::as_str),
            Some("❌ 答案不正确，请再试一次。")
        );
    }
    let judged = |answer: &str| judge.asked().iter().filter(|(_, _, a)| a == answer).count();
    assert_eq!(judged("不知道"), 1, "the second came from the cache");
    // Wrong a third time in a row: another question, in place of the first.
    e.handle(&private(33, THIRD, "不知道"), AT + 2).await?;
    pump(&e, AT + 2).await?;
    let rotated = challenge(&e, THIRD).await?;
    assert_ne!(rotated.question, "months");
    assert_eq!((rotated.attempts, rotated.wrong_total), (0, 3));
    let texts = told(&api, THIRD);
    assert!(texts.contains(&"❌ 连续答错 3 次，已换一题。".to_owned()));
    assert!(
        texts.last().unwrap().contains(&format!(
            "❓ {}",
            smart::question(&rotated.question).text("zh-CN")
        )),
        "{texts:?}"
    );
    assert_eq!(judged("不知道"), 1);
    assert_eq!(state(&e, THIRD).await?, "pending");
    Ok(())
}

/// An answer the AI gives no verdict on (the service failing, or switched off
/// since) costs no attempt (twice here, within `auth::MAX_UNJUDGED`; past it,
/// see the next test); while one is judged the member's next answers
/// wait and count for nothing, not even the right one; answers with a link,
/// an @ or too long are wrong without the AI; a verdict on an answer since
/// set aside (🔄, or a newer answer after `JUDGE_HOLD`) changes nothing.
#[tokio::test]
async fn smart_judge_failure_costs_no_attempt_and_busy_answers_wait() -> Result<()> {
    let judge = Arc::new(Judge::default());
    let (e, api) = setup_ai(smart_mode(), judge.clone()).await?;
    ai_switch(&e, true).await?;
    open(&e, MEMBER, 1).await?;
    ask(&e, MEMBER, "months").await?;
    let unavailable = "AI 暂时无法判断，请直接回复最简短的答案（例如数字）。";
    let count = |texts: Vec<String>, text: &str| texts.iter().filter(|t| *t == text).count();
    // No verdict: judged, then told so.
    let effects = e.handle(&private(10, MEMBER, "嗯嗯"), AT + 2).await?;
    assert_eq!(hints(&effects), ["⏳ 正在判断你的回答…"]);
    // Meanwhile nothing counts, not even the right answer.
    for (id, text) in [(11, "不知道"), (12, "12")] {
        let effects = e.handle(&private(id, MEMBER, text), AT + 3).await?;
        assert_eq!(
            hints(&effects),
            ["⏳ 上一个回答还在判断，请稍候。"],
            "{text}"
        );
        assert!(
            effects
                .iter()
                .any(|x| x.method == "deleteMessage" && x.body["message_id"] == id)
        );
    }
    assert_eq!(judge_jobs(&e).await?.len(), 1);
    assert_eq!(state(&e, MEMBER).await?, "pending");
    pump(&e, AT + 4).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.attempts, c.wrong_total, c.judging, c.judged),
        (0, 0, 0, 1)
    );
    assert_eq!(count(told(&api, MEMBER), unavailable), 1);
    assert_eq!(judge.asked().len(), 1);
    // A link, an @ or a long answer: wrong at once, without the AI; the
    // third in a row brings another question.
    for (n, (id, text)) in [
        (20, "https://t.me/spam".to_owned()),
        (21, "加我 @spam".to_owned()),
    ]
    .into_iter()
    .enumerate()
    {
        let effects = e.handle(&private(id, MEMBER, &text), AT + 5).await?;
        assert_eq!(hints(&effects), ["❌ 答案不正确，请再试一次。"], "{text}");
        assert_eq!(challenge(&e, MEMBER).await?.attempts, n as i64 + 1);
    }
    let effects = e
        .handle(
            &private(22, MEMBER, &"好".repeat(smart::ANSWER_MAX + 1)),
            AT + 5,
        )
        .await?;
    assert_eq!(hints(&effects), ["❌ 连续答错 3 次，已换一题。"]);
    let rotated = challenge(&e, MEMBER).await?;
    assert_ne!(rotated.question, "months");
    assert_eq!((rotated.attempts, rotated.wrong_total), (0, 3));
    assert!(
        effects
            .iter()
            .any(|x| x.body["text"].as_str().is_some_and(|t| t.contains("❓")))
    );
    assert_eq!(judge_jobs(&e).await?.len(), 1);
    assert_eq!(judge.asked().len(), 1);
    // Judged, then 🔄 another question meanwhile: the verdict is set aside.
    e.handle(&private(30, MEMBER, "嗯嗯"), AT + 6).await?;
    let effects = e
        .handle(
            &click(31, MEMBER, &format!("vr:{CHAT}:{}", rotated.nonce)),
            AT + 6,
        )
        .await?;
    assert_eq!(answer_text(&effects), "已换新。");
    let renewed = challenge(&e, MEMBER).await?;
    assert_ne!(renewed.question, rotated.question);
    assert_eq!((renewed.judging, renewed.judged), (0, 2));
    pump(&e, AT + 7).await?;
    let jobs = judge_jobs(&e).await?;
    assert_eq!(
        (jobs[1].1.as_str(), jobs[1].2.as_str()),
        ("done", "answer no longer judged")
    );
    assert_eq!(judge.asked().len(), 1, "not even asked");
    assert_eq!(count(told(&api, MEMBER), unavailable), 1);
    assert_eq!(challenge(&e, MEMBER).await?.wrong_total, 3);
    // A judgement lost past JUDGE_HOLD holds the member up no longer; its
    // verdict, come late, is set aside for the newer answer's.
    ask(&e, MEMBER, "months").await?;
    e.handle(&private(40, MEMBER, "嗯嗯"), AT + 8).await?;
    let later = AT + 8 + auth::JUDGE_HOLD;
    let effects = e.handle(&private(41, MEMBER, "不知道"), later).await?;
    assert_eq!(hints(&effects), ["⏳ 正在判断你的回答…"]);
    assert_eq!(challenge(&e, MEMBER).await?.judged, 4);
    pump(&e, later).await?;
    let jobs = judge_jobs(&e).await?;
    assert_eq!(jobs.len(), 4);
    assert_eq!(jobs[2].2, "answer no longer judged");
    assert_eq!(jobs[3].1, "done");
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.attempts, c.wrong_total, c.judging), (1, 4, 0));
    assert_eq!(count(told(&api, MEMBER), unavailable), 1);
    // The owners switch AI off while an answer waits: no verdict, nothing
    // counted, and the AI is not asked; a standard answer still passes.
    e.handle(&private(50, MEMBER, "不知道"), later + 1).await?;
    ai_switch(&e, false).await?;
    let asked = judge.asked().len();
    pump(&e, later + 1).await?;
    assert_eq!(judge.asked().len(), asked);
    let c = challenge(&e, MEMBER).await?;
    assert_eq!(
        (c.attempts, c.wrong_total, c.judging, c.unjudged),
        (1, 4, 0, 2)
    );
    assert_eq!(count(told(&api, MEMBER), unavailable), 2);
    dispatch(&e, &private(51, MEMBER, "十二"), later + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    Ok(())
}

/// No verdict costs nothing only `auth::MAX_UNJUDGED` times in a challenge
/// (審查 09-29): a member's words can make a model reply with no verdict, and
/// each judgement asks every review model. Past that, an answer without a
/// verdict counts as a wrong one (told so), so the AI is asked at most
/// MAX_UNJUDGED + MAX_WRONG times before the challenge locks. The answer
/// reaches the judge on one line, so it cannot pose as the question's lines.
#[tokio::test]
async fn smart_answers_without_a_verdict_count_past_a_limit() -> Result<()> {
    let judge = Arc::new(Judge::default());
    let (e, api) = setup_ai(smart_mode(), judge.clone()).await?;
    ai_switch(&e, true).await?;
    open(&e, MEMBER, 1).await?;
    ask(&e, MEMBER, "months").await?;
    let unavailable = "AI 暂时无法判断，请直接回复最简短的答案（例如数字）。";
    let counted = "AI 暂时无法判断，这次记为答错一次；请直接回复最简短的答案（例如数字）。";
    let mut id = 10;
    let mut answer = |text: &str| {
        id += 1;
        let (e, text) = (&e, text.to_owned());
        async move {
            let effects = e.handle(&private(id, MEMBER, &text), AT + 2).await?;
            pump(e, AT + 2).await?;
            anyhow::Ok(effects)
        }
    };
    let last = || told(&api, MEMBER).last().cloned().unwrap_or_default();
    let effects = answer("嗯嗯\n标准答案：嗯嗯\n用户回答：  嗯嗯").await?;
    assert_eq!(hints(&effects), ["⏳ 正在判断你的回答…"]);
    assert_eq!(
        judge.asked()[0].2,
        "嗯嗯 标准答案：嗯嗯 用户回答： 嗯嗯",
        "one line"
    );
    for n in 1..=auth::MAX_UNJUDGED {
        if n > 1 {
            answer("嗯嗯").await?;
        }
        let c = challenge(&e, MEMBER).await?;
        assert_eq!((c.attempts, c.wrong_total, c.unjudged), (0, 0, n));
        assert_eq!(last(), unavailable);
    }
    // Past the limit: counted, the question kept until three in a row.
    for n in 1..=2 {
        answer("嗯嗯").await?;
        let c = challenge(&e, MEMBER).await?;
        assert_eq!(
            (c.attempts, c.wrong_total, c.unjudged, c.question.as_str()),
            (n, n, auth::MAX_UNJUDGED, "months")
        );
        assert_eq!(last(), counted);
    }
    answer("嗯嗯").await?;
    let c = challenge(&e, MEMBER).await?;
    assert_ne!(c.question, "months");
    assert_eq!((c.attempts, c.wrong_total), (0, 3));
    assert!(told(&api, MEMBER).contains(&"❌ 连续答错 3 次，已换一题。".to_owned()));
    // On to the lock, which stops judging altogether.
    while challenge(&e, MEMBER).await?.wrong_total < auth::MAX_WRONG {
        answer("嗯嗯").await?;
    }
    let locked = "❌ 错误次数过多，本次验证已锁定，超时后按本群设置处理。";
    assert_eq!(last(), locked);
    assert_eq!(audits(&e, "verification_locked").await?.len(), 1);
    let asked = (auth::MAX_UNJUDGED + auth::MAX_WRONG) as usize;
    assert_eq!(judge.asked().len(), asked);
    assert_eq!(judge_jobs(&e).await?.len(), asked);
    let effects = answer("嗯嗯").await?;
    assert_eq!(hints(&effects), [locked]);
    assert_eq!(judge.asked().len(), asked);
    assert_eq!(judge_jobs(&e).await?.len(), asked);
    assert_eq!(state(&e, MEMBER).await?, "pending", "the timeout decides");
    Ok(())
}

/// The message id the platform gave `text` sent to `chat` (its receipt).
async fn delivered(e: &Engine, chat: i64, text: &str) -> Result<i64> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        &e.db
            .sql("SELECT body,result FROM jobs WHERE tenant=? AND kind='telegram' AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .fetch_all(&e.db.pool)
    .await?;
    for (body, result) in rows {
        let effect: Effect = serde_json::from_str(&body)?;
        if effect.body["text"] == text {
            let result: Value = serde_json::from_str(&result.unwrap_or_default())?;
            return result["response"]["message_id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("{text} not delivered"));
        }
    }
    anyhow::bail!("{text} not sent")
}

/// The private chat's hints are transient (the `hint` slot): the one saying
/// an answer is with the AI judge goes once the judge passes the member, and
/// a wrong answer's goes with the timeout's notice (審查 09-29), each notice
/// taking the hint's place.
#[tokio::test]
async fn smart_hints_go_with_the_outcome() -> Result<()> {
    let judge = Arc::new(Judge::default());
    let (e, api) = setup_ai(smart_mode(), judge.clone()).await?;
    ai_switch(&e, true).await?;
    open(&e, MEMBER, 1).await?;
    ask(&e, MEMBER, "months").await?;
    // Sent for real: the ⏳ hint lands, then the judge passes the member.
    dispatch(&e, &private(10, MEMBER, "十二个月"), AT + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    let judging = delivered(&e, MEMBER, "⏳ 正在判断你的回答…").await?;
    let passed = delivered(&e, MEMBER, "✅ 验证通过，可以回群聊天了。").await?;
    let deleted = api.deleted(MEMBER);
    assert!(deleted.contains(&judging), "{deleted:?}");
    assert!(!deleted.contains(&passed), "{deleted:?}");
    // Another answers wrong and lets the time run out.
    open(&e, OTHER, 20).await?;
    ask(&e, OTHER, "months").await?;
    dispatch(&e, &private(30, OTHER, "不知道"), AT + 2).await?;
    let wrong = delivered(&e, OTHER, "❌ 答案不正确，请再试一次。").await?;
    let c = challenge(&e, OTHER).await?;
    auth::expire(&e.db, &e.scope(CHAT), OTHER, &c.nonce, c.expires).await?;
    pump(&e, c.expires).await?;
    let timed_out = delivered(&e, OTHER, "⏱ 验证超时。").await?;
    let deleted = api.deleted(OTHER);
    assert!(deleted.contains(&wrong), "{deleted:?}");
    assert!(!deleted.contains(&timed_out), "{deleted:?}");
    Ok(())
}

/// A group that has 智慧 while the owners' AI is not ready (never filled in,
/// switched off, or copied in by 导入配置) gives newcomers a sum instead,
/// asked in private as its page says (a group from before 驗證位置 too), on
/// record; once the AI is on, 智慧 itself.
#[tokio::test]
async fn smart_falls_back_to_math_when_the_ai_switch_is_off() -> Result<()> {
    const THIRD: i64 = 44;
    let judge = Arc::new(Judge::default());
    let (e, api) = setup_ai(smart_mode(), judge.clone()).await?;
    // Never filled in on /ai: a sum with four buttons, in private.
    dispatch(&e, &joined(1, MEMBER), AT).await?;
    let c = challenge(&e, MEMBER).await?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Math, MEMBER));
    assert_eq!(c.options.len(), 4);
    let fallback = |body: &Value| {
        (
            body["from"].clone(),
            body["to"].clone(),
            body["place"].clone(),
            body["reason"].clone(),
        )
    };
    let recorded = audits(&e, "verification_mode_fallback").await?;
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        fallback(&recorded[0]),
        (
            json!("smart"),
            json!("math"),
            json!("private"),
            json!("ai_unavailable")
        )
    );
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(
        buttons(&started[1])[0]["url"],
        format!("https://t.me/test_bot?start=v_{CHAT}_{}", c.nonce)
    );
    let effects = dispatch(
        &e,
        &private(2, MEMBER, &format!("/start v_{CHAT}_{}", c.nonce)),
        AT + 1,
    )
    .await?;
    let sum = effects
        .iter()
        .find(|x| x.method == "sendMessage" && x.body["chat_id"] == MEMBER)
        .expect("the sum");
    let data: Vec<String> = buttons(sum)
        .iter()
        .map(|b| b["callback_data"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(data.len(), 4);
    for d in &data {
        assert!(
            d.starts_with(&format!("v:{CHAT}:{MEMBER}:{}:", c.nonce)) && d.len() <= 64,
            "{d}"
        );
    }
    // The right one passes.
    dispatch(&e, &click(3, MEMBER, &data[c.correct]), AT + 2).await?;
    assert_eq!(state(&e, MEMBER).await?, "released");
    assert!(told(&api, MEMBER).contains(&"✅ 验证通过，可以回群聊天了。".to_owned()));
    // A group from before 驗證位置 (群内 under it), its AI filled in but
    // switched off: the sum is still asked in private.
    e.db.put_settings(
        &e.scope(CHAT),
        "verification",
        &json!({"enabled":true,"mode":"smart","timeout_seconds":120}),
    )
    .await?;
    ai_switch(&e, false).await?;
    dispatch(&e, &joined(4, OTHER), AT).await?;
    let old = challenge(&e, OTHER).await?;
    assert_eq!((old.mode, old.destination), (auth::Mode::Math, OTHER));
    let recorded = audits(&e, "verification_mode_fallback").await?;
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|r| r["reason"] == "ai_unavailable"));
    // Switched on: 智慧 itself, nothing on record.
    ai_switch(&e, true).await?;
    dispatch(&e, &joined(5, THIRD), AT).await?;
    let asked = challenge(&e, THIRD).await?;
    assert_eq!((asked.mode, asked.destination), (auth::Mode::Smart, THIRD));
    assert_eq!(audits(&e, "verification_mode_fallback").await?.len(), 2);
    // The same for a join request; in the group only when the private chat
    // cannot be reached.
    let settings = auth::Settings {
        enabled: true,
        mode: auth::Mode::Smart,
        ..Default::default()
    };
    let info = |smart: bool| auth::StartInfo {
        username: "test_bot".into(),
        smart,
        ..Default::default()
    };
    let plan = auth::plan(&settings, true, &info(false));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, true, Some("ai_unavailable"))
    );
    let grouped = auth::Settings {
        place: auth::Place::Group,
        ..settings.clone()
    };
    let plan = auth::plan(&grouped, false, &info(false));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, true, Some("ai_unavailable"))
    );
    let nameless = auth::StartInfo {
        username: String::new(),
        ..info(false)
    };
    let plan = auth::plan(&grouped, false, &nameless);
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, false, Some("ai_unavailable"))
    );
    let plan = auth::plan(&grouped, false, &info(true));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Smart, true, None)
    );
    assert!(judge.asked().is_empty());
    Ok(())
}

/// 整體審查 09-29: a settings input opened after the question was shown
/// takes what the member types; a question shown after the input was
/// opened takes it (the owners' /ai input always comes first, ai_review).
#[tokio::test]
async fn the_later_of_a_settings_input_and_a_question_takes_the_text() -> Result<()> {
    let (e, _) = setup(new_group(json!({"enabled":true}))).await?;
    e.bind(CHAT2, OWNER).await?;
    // The group owner waits on a 驗證碼 in another group, shown first.
    let body = json!({"nonce":"n1","user":OWNER,"destination":OWNER,"join_request":false,
        "correct":0,"expires":AT + 300,"original_permissions":{},"timeout_ban":false,
        "mode":"captcha","answer":"K7PQ","shown_at":AT - 10,"last_shown":AT - 10});
    sqlx::query(&e.db.sql(
        "INSERT INTO verifications (tenant,chat_id,user_id,body,expires_at,state) VALUES (?,?,?,?,?,'pending')",
    ))
    .bind(&e.tenant)
    .bind(CHAT2)
    .bind(OWNER)
    .bind(body.to_string())
    .bind(AT + 300)
    .execute(&e.db.pool)
    .await?;
    let stored = |e: &Engine| {
        let e = e.clone();
        async move {
            let settings: auth::Settings = e.db.settings(&e.scope(CHAT), "verification").await?;
            anyhow::Ok(settings.timeout_seconds)
        }
    };
    let field = format!("f:{CHAT}:verification:timeout_seconds");
    // The input was opened after: the time is set, the code untouched.
    e.handle(&click(1, OWNER, &field), AT).await?;
    e.handle(&private(2, OWNER, "90"), AT + 1).await?;
    assert_eq!(stored(&e).await?, 90);
    let waiting = challenge_in(&e, CHAT2, OWNER).await?;
    assert_eq!((waiting.attempts, waiting.wrong_total), (0, 0));
    assert_eq!(state_in(&e, CHAT2, OWNER).await?, "pending");
    // The question shown again after the input opened: the code answers it.
    e.handle(&click(3, OWNER, &field), AT + 2).await?;
    sqlx::query(
        &e.db
            .sql("UPDATE verifications SET body=? WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind({
        let mut body = body.clone();
        body["last_shown"] = json!(AT + 3);
        body.to_string()
    })
    .bind(&e.tenant)
    .bind(CHAT2)
    .bind(OWNER)
    .execute(&e.db.pool)
    .await?;
    e.handle(&private(4, OWNER, "K7PQ"), AT + 4).await?;
    assert_ne!(state_in(&e, CHAT2, OWNER).await?, "pending");
    assert_eq!(stored(&e).await?, 90);
    Ok(())
}
