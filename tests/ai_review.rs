//! AI 審核 and the rest of the 哈士奇 integration (09-27): the screening and
//! review cascade, newcomer selection, the queued review and its notice, the
//! administrators' buttons, the self-service sum, the open-door words, the
//! link notice, 解, 咬他 and the channel's automatic forwards; and (09-28) the
//! owners' AI service page (/ai), without which no AI part runs.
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
    moderation::{
        ai::{self, Models, Reviewer, Service, ServiceConfig},
        memory,
        modlog::{self, Entry},
        rules::{Door, LinkBlockSettings, SpamSettings, SpeakSettings, WarnSettings},
    },
    runtime,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;
/// The deployment's ENCRYPTION_KEY in these tests.
const SECRET: [u8; 32] = [7; 32];
/// OWNER is also the bot's owner (GOUER_OWNER_USERS) in this test binary.
fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// Members as the platform reports them, where a test says so (10-05:
    /// the sum's deadline asks whether the member is still muted).
    members: Mutex<HashMap<i64, Value>>,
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
                let user = body["user_id"].as_i64().unwrap();
                if let Some(member) = self.members.lock().unwrap().get(&user) {
                    return Ok(member.clone());
                }
                match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | 99 => {
                        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":user}})
                    }
                    _ => json!({"status":"restricted","is_member":true,"user":{"id":user}}),
                }
            }
            "getChat" => {
                json!({"id":CHAT,"type":"supergroup","title":"Test group","permissions":{"can_send_messages":true}})
            }
            "sendMessage" => json!({"message_id":50,"date":AT}),
            // The edited message comes back, as from the platform.
            "editMessageText" => json!({"message_id":body["message_id"],"date":AT}),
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

/// Screening scores by text; review answers by model.
#[derive(Default)]
struct Fake {
    screen: HashMap<String, f64>,
    reviews: HashMap<String, (bool, i64)>,
    asked: Mutex<Vec<String>>,
    /// The memory's ads each review was shown (09-30).
    examples: Mutex<Vec<String>>,
}
#[async_trait]
impl Models for Fake {
    fn screen_model(&self) -> String {
        "jev-1.13".into()
    }
    fn review_models(&self) -> Vec<String> {
        vec!["slow".into(), "fast".into()]
    }
    async fn screen(&self, text: &str) -> Option<f64> {
        self.asked.lock().unwrap().push(format!("screen:{text}"));
        self.screen.get(text).copied()
    }
    async fn review(&self, model: &str, text: &str) -> Option<(bool, i64, String)> {
        self.asked.lock().unwrap().push(format!("{model}:{text}"));
        if model == "slow" {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        self.reviews
            .get(model)
            .map(|(spam, confidence)| (*spam, *confidence, format!("{model} says")))
    }
    async fn review_with(
        &self,
        model: &str,
        text: &str,
        examples: &[String],
    ) -> Option<(bool, i64, String)> {
        self.examples
            .lock()
            .unwrap()
            .extend(examples.iter().cloned());
        self.review(model, text).await
    }
}
fn fake(screen: &[(&str, f64)], reviews: &[(&str, bool, i64)]) -> Arc<Fake> {
    Arc::new(Fake {
        screen: screen.iter().map(|(t, p)| ((*t).into(), *p)).collect(),
        reviews: reviews
            .iter()
            .map(|(m, s, c)| ((*m).into(), (*s, *c)))
            .collect(),
        asked: Mutex::default(),
        examples: Mutex::default(),
    })
}

/// `Some(models)`: the owners filled in the API and switched AI on; `None`:
/// nothing filled in yet (the models stand ready for when it is).
async fn setup(models: Option<Arc<Fake>>) -> Result<(Engine, Arc<Api>)> {
    owners();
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
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::new(Service::with_models(
            SECRET,
            models.clone().unwrap_or_else(|| {
                fake(
                    &[("测试连线：大家好，今晚几点开会？", 0.1)],
                    &[("fast", false, 90)],
                )
            }) as Arc<dyn Models>,
        )),
    };
    e.bind(CHAT, OWNER).await?;
    // The administrator ADMIN manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, 0).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    if models.is_some() {
        switch_on(&e).await?;
    }
    Ok((e, api))
}
/// The owners' AI service, filled in and switched on.
async fn switch_on(e: &Engine) -> Result<()> {
    let config = ServiceConfig {
        enabled: true,
        key: e.ai.seal(&e.tenant, "sk-test-key-0000")?,
        key_hint: "0000".into(),
        ..Default::default()
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await
}
fn message(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Mem<ber"},"text":text}})).unwrap()
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"Mem"},"text":text}})).unwrap()
}
fn reply(id: i64, from: i64, text: &str, target: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Actor"},"text":text,
        "reply_to_message":{"message_id":7,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":target,"first_name":"Target"},"text":"hi"}}})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"Admin"},"data":data,
        "message":{"message_id":60,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":99,"is_bot":true},"text":"🚫 AI 攔截廣告"}}})).unwrap()
}
async fn review_jobs(e: &Engine) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT id FROM jobs WHERE tenant=? AND kind='ai_review' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}
/// Run every queued review; the effects they queued, in order.
async fn run_reviews(e: &Engine) -> Result<Vec<Effect>> {
    let ids = review_jobs(e).await?;
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        runtime::execute_job_at(e, &job, AT).await?;
    }
    let mut effects = vec![];
    for id in ids {
        let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{id}%"))
        .fetch_all(&e.db.pool)
        .await?;
        for body in bodies {
            effects.push(serde_json::from_str(&body)?);
        }
    }
    Ok(effects)
}
fn methods(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|e| e.method.as_str()).collect()
}
fn texts(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|")
}

#[tokio::test]
async fn the_cascade_passes_blocks_races_and_falls_back() {
    let models = fake(
        &[
            ("hello", 0.2),
            ("buy now", 0.95),
            ("grey", 0.5),
            ("greyer", 0.7),
        ],
        &[("fast", true, 77)],
    );
    let reviewer = Reviewer::new(models.clone());
    let v = reviewer.judge("hello", AT).await;
    assert!(!v.spam && v.score == 20 && v.stage == "screen");
    let v = reviewer.judge("buy now", AT).await;
    assert!(v.spam && v.score == 95 && v.stage == "screen");
    // The grey zone goes to the review models; the first usable answer wins.
    let v = reviewer.judge("grey", AT).await;
    assert!(v.spam && v.score == 77 && v.engine == "fast" && v.stage == "review");
    // The same text within a minute is not asked again.
    let asked = models.asked.lock().unwrap().len();
    reviewer.judge("grey", AT + 30).await;
    assert_eq!(models.asked.lock().unwrap().len(), asked);
    // No review model answers: the screening score decides from 0.65.
    let silent = Reviewer::new(fake(&[("greyer", 0.7), ("grey", 0.5)], &[]));
    let v = silent.judge("greyer", AT).await;
    assert!(v.spam && v.score == 70 && v.stage == "fallback");
    let v = silent.judge("grey", AT).await;
    assert!(!v.spam && v.stage == "pass");
    // A screening failure goes straight to the review models.
    let v = reviewer.judge("unknown text", AT).await;
    assert!(v.spam && v.engine == "fast");
}

#[tokio::test]
async fn newcomers_are_queued_and_others_are_not() -> Result<()> {
    let (e, _) = setup(Some(fake(&[], &[]))).await?;
    e.handle(&message(1, MEMBER, "first words"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    // Five earlier messages and no seen join: an established member.
    for id in 2..=6 {
        e.handle(&message(id, 43, "chat"), AT).await?;
    }
    let before = review_jobs(&e).await?.len();
    e.handle(&message(7, 43, "still chatting"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    // Administrators and the channel's automatic forwards are never reviewed.
    e.handle(&message(8, ADMIN, "admin text"), AT).await?;
    let mut forward = message(9, 777000, "channel post");
    forward
        .message
        .as_mut()
        .unwrap()
        .extra
        .insert("is_automatic_forward".into(), json!(true));
    e.handle(&forward, AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    // Switched off: nothing is queued.
    e.db.put_settings(&e.scope(CHAT), "ai", &ai::Settings::default())
        .await?;
    e.handle(&message(10, 44, "new member"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    Ok(())
}

#[tokio::test]
async fn without_the_service_nothing_is_queued() -> Result<()> {
    let (e, _) = setup(None).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    assert!(review_jobs(&e).await?.is_empty());
    let effects = e.handle(&message(2, ADMIN, "测 buy now"), AT).await?;
    assert!(texts(&effects).contains("尚未開啟") && texts(&effects).contains("/ai"));
    Ok(())
}

#[tokio::test]
async fn spam_is_deleted_muted_and_announced_with_buttons() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.95), ("cheap", 0.7)], &[]))).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    let effects = run_reviews(&e).await?;
    // The queued moderation passed its send-time checks and reached the platform.
    let sent: Vec<(String, Value)> = api.calls.lock().unwrap().clone();
    assert!(
        sent.iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 1)
    );
    assert!(sent.iter().any(|(m, b)| m == "restrictChatMember"
        && b["user_id"] == MEMBER
        && b["until_date"].as_i64().is_some_and(|t| t > AT)));
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert!(
        effects[..2]
            .iter()
            .all(|x| x.body["_automatic_moderation"]["module"] == "ai")
    );
    // Once sent, the mute is on the moderation log as the review's (09-28).
    let logged: Vec<(i64, i64, String, String)> =
        sqlx::query_as(&e.db.sql(
            "SELECT actor,target,action,detail FROM moderation_log WHERE tenant=? AND chat_id=?",
        ))
        .bind(&e.tenant)
        .bind(CHAT)
        .fetch_all(&e.db.pool)
        .await?;
    assert_eq!(logged.len(), 1);
    let (actor, target, action, detail) = &logged[0];
    let detail: Value = serde_json::from_str(detail)?;
    assert_eq!((*actor, *target, action.as_str()), (0, MEMBER, "mute"));
    assert_eq!(detail["source"], "ai");
    assert_eq!(
        detail["seconds"].as_i64(),
        effects[1].body["until_date"]
            .as_i64()
            .map(|until| until - AT)
    );
    let notice = &effects[2].body;
    let text = notice["text"].as_str().unwrap();
    assert!(text.contains("95%") && text.contains("Mem&lt;ber") && text.contains("刪除訊息並禁言"));
    let keyboard = notice["reply_markup"]["inline_keyboard"].to_string();
    for data in ["ai:ok:42", "ai:free:42", "ai:ban:42", "start=appeal"] {
        assert!(keyboard.contains(data), "{keyboard}");
    }
    // Below the mute score: deleted only, no appeal.
    e.handle(&message(2, 45, "cheap"), AT).await?;
    let effects = run_reviews(&e).await?;
    let last: Vec<&Effect> = effects
        .iter()
        .filter(|x| {
            x.body["_automatic_moderation"]["user"] == 45
                || x.body["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("tg://user?id=45"))
        })
        .collect();
    assert_eq!(
        last.iter().map(|x| x.method.as_str()).collect::<Vec<_>>(),
        vec!["deleteMessage", "sendMessage"]
    );
    assert!(
        !last[1].body["reply_markup"]
            .to_string()
            .contains("start=appeal")
    );
    Ok(())
}

#[tokio::test]
async fn an_administrators_test_only_reports() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    assert!(
        e.handle(&message(1, ADMIN, "测 buy now"), AT)
            .await?
            .is_empty()
    );
    let effects = run_reviews(&e).await?;
    assert_eq!(methods(&effects), vec!["sendMessage"]);
    assert!(texts(&effects).contains("AI 審核測試") && texts(&effects).contains("95%"));
    Ok(())
}

#[tokio::test]
async fn notice_buttons_are_for_administrators_and_checked_live() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    let effects = e.handle(&click(2, 43, "ai:free:42"), AT).await?;
    assert_eq!(methods(&effects), vec!["answerCallbackQuery"]);
    assert_eq!(effects[0].body["show_alert"], true);
    let effects = e.handle(&click(3, ADMIN, "ai:free:42"), AT).await?;
    assert_eq!(
        methods(&effects),
        vec![
            "answerCallbackQuery",
            "editMessageText",
            "restrictChatMember"
        ]
    );
    assert!(effects[2].body.get("_manual_moderation").is_some());
    // Recorded under the administrator, from the review's notice.
    assert_eq!(
        modlog::from_effect(&effects[2]),
        Some(Entry::new(ADMIN, MEMBER, "unmute", "ai"))
    );
    assert!(
        effects[1].body["text"]
            .as_str()
            .unwrap()
            .contains("已解除禁言")
    );
    // The appeal is gone with the mute.
    let effects = e.handle(&private(4, MEMBER, "/start appeal"), AT).await?;
    assert!(texts(&effects).contains("沒有可以自助解封"));
    let effects = e.handle(&click(5, ADMIN, "ai:ban:42"), AT).await?;
    assert_eq!(methods(&effects)[2], "banChatMember");
    assert_eq!(
        modlog::from_effect(&effects[2]),
        Some(Entry::new(ADMIN, MEMBER, "ban", "ai"))
    );
    Ok(())
}

#[tokio::test]
async fn a_muted_member_unmutes_by_answering_the_sum() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    let effects = e.handle(&private(2, MEMBER, "/start appeal"), AT).await?;
    let text = texts(&effects);
    assert!(
        text.contains("Test group") && text.contains(" = ?"),
        "{text}"
    );
    let answer: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT answer FROM ai_appeals WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    let effects = e
        .handle(&private(3, MEMBER, &(answer + 1).to_string()), AT)
        .await?;
    assert!(texts(&effects).contains("答案錯誤"));
    let effects = e
        .handle(&private(4, MEMBER, &answer.to_string()), AT)
        .await?;
    assert_eq!(methods(&effects), vec!["restrictChatMember", "sendMessage"]);
    assert_eq!(effects[0].body["permissions"]["can_send_messages"], true);
    // On the moderation log as the member's own self-service unmute.
    assert_eq!(
        modlog::from_effect(&effects[0]),
        Some(Entry::new(MEMBER, MEMBER, "unmute", "appeal"))
    );
    // Once passed, numbers are ordinary private messages again.
    assert!(e.handle(&private(5, MEMBER, "12"), AT).await?.is_empty());
    // Three wrong answers end the sum; late answers are refused. A new sum
    // comes after the ten-minute wait (09-28).
    e.handle(&message(6, 46, "buy now"), AT).await?;
    run_reviews(&e).await?;
    e.handle(&private(7, 46, "/start appeal"), AT).await?;
    for id in 8..=9 {
        e.handle(&private(id, 46, "0"), AT).await?;
    }
    assert!(texts(&e.handle(&private(10, 46, "0"), AT).await?).contains("答錯太多次"));
    e.handle(&private(11, 46, "/start appeal"), AT + 601)
        .await?;
    assert!(texts(&e.handle(&private(12, 46, "0"), AT + 601 + 181).await?).contains("逾時"));
    Ok(())
}

#[tokio::test]
async fn the_open_door_lets_links_through_for_a_while() -> Result<()> {
    let (e, _) = setup(None).await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            notice: true,
            mentions: true,
            ..Default::default()
        },
    )
    .await?;
    let deletes = |e: &Engine| {
        let e = e.clone();
        async move {
            let n: i64 =
                sqlx::query_scalar(&e.db.sql(
                    "SELECT COUNT(*) FROM jobs WHERE tenant=? AND body LIKE '%deleteMessage%'",
                ))
                .bind(&e.tenant)
                .fetch_one(&e.db.pool)
                .await?;
            anyhow::Ok(n)
        }
    };
    let mut mention = message(1, MEMBER, "ask @someone");
    mention.message.as_mut().unwrap().entities =
        vec![json!({"type":"mention","offset":4,"length":8})];
    e.handle(&mention, AT).await?;
    assert_eq!(deletes(&e).await?, 1);
    let notice: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE '%linknotice%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(notice, 1);
    // A member cannot open the door; an administrator is told only the owner
    // can (09-28); the owner can, in either script.
    assert!(e.handle(&message(2, MEMBER, "开门"), AT).await?.is_empty());
    let refused = e.handle(&message(3, ADMIN, "開門 2h"), AT).await?;
    assert!(texts(&refused).contains("只有業主可以開門"), "{refused:?}");
    assert_eq!(refused[0].body["_after_send"]["delete_after"], 15);
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.open_until, 0);
    let effects = e.handle(&message(30, OWNER, "開門 2h"), AT).await?;
    assert!(texts(&effects).contains("2小時"));
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.open_until, AT + 7200);
    e.handle(&message(4, MEMBER, "see https://example.com"), AT + 60)
        .await?;
    assert_eq!(deletes(&e).await?, 1);
    // Closing restores every link rule at once; any administrator may close.
    e.handle(&message(5, ADMIN, "关门"), AT + 120).await?;
    e.handle(&message(6, MEMBER, "see https://example.com"), AT + 180)
        .await?;
    assert_eq!(deletes(&e).await?, 2);
    Ok(())
}

#[tokio::test]
async fn unmute_word_and_bite() -> Result<()> {
    let (e, _) = setup(None).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            bite: true,
            ..Default::default()
        },
    )
    .await?;
    let effects = e.handle(&reply(1, ADMIN, "解", MEMBER), AT).await?;
    assert!(texts(&effects).contains("已解除禁言"));
    assert!(
        effects
            .iter()
            .any(|x| x.method == "restrictChatMember" && x.body.get("_manual_moderation").is_some())
    );
    // Administrators cannot be bitten; members can, for the set minutes.
    assert!(!texts(&e.handle(&reply(2, ADMIN, "咬他", OWNER), AT).await?).contains("汪"));
    let effects = e.handle(&reply(3, ADMIN, "咬他", MEMBER), AT).await?;
    assert!(texts(&effects).contains("5 分鐘"));
    let effects = e.handle(&message(4, MEMBER, "hello"), AT + 60).await?;
    assert!(texts(&effects).contains("tg://user?id=42"));
    let effects = e
        .handle(&message(5, MEMBER, "hello again"), AT + 301)
        .await?;
    assert!(!texts(&effects).contains("tg://user?id=42"));
    Ok(())
}

#[tokio::test]
async fn automatic_forwards_are_not_treated_as_spam() -> Result<()> {
    let (e, _) = setup(None).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            channels: true,
            forwards: true,
            ..Default::default()
        },
    )
    .await?;
    let mut forward: Update = serde_json::from_value(
        json!({"update_id":1,"message":{"message_id":1,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":777000,"first_name":"Telegram"},"sender_chat":{"id":-100777,"type":"channel","title":"News"},"text":"channel post",
        "forward_origin":{"type":"channel","chat":{"id":-100777,"type":"channel"},"message_id":3,"date":AT}}}),
    )?;
    // Control: an ordinary forward from the channel is removed.
    assert!(methods(&e.handle(&forward, AT).await?).contains(&"deleteMessage"));
    let message = forward.message.as_mut().unwrap();
    message.message_id = 2;
    message
        .extra
        .insert("is_automatic_forward".into(), json!(true));
    forward.update_id = 2;
    assert!(!methods(&e.handle(&forward, AT).await?).contains(&"deleteMessage"));
    Ok(())
}

fn private_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":from,"first_name":"Owner"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// Run the queued 測試連線 (`ai_probe`); the page it redraws.
async fn probe_report(e: &Engine) -> Result<String> {
    let prefix = format!("{}:aiprobe:", e.tenant);
    for job in e.db.claim_prefixed_jobs(&e.tenant, &prefix, AT).await? {
        runtime::execute_job_at(e, &job, AT).await?;
    }
    let pages: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{prefix}%"))
    .fetch_all(&e.db.pool)
    .await?;
    Ok(pages.join("|"))
}
fn screen_of(effects: &[Effect]) -> String {
    effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .map(|x| x.body.to_string())
        .unwrap_or_default()
}

#[tokio::test]
async fn the_new_pages_render_in_every_language_and_return_in_place() -> Result<()> {
    let (e, _) = setup(None).await?;
    for (id, language) in [(1, "zh-TW"), (10, "zh-CN"), (20, "en")] {
        e.handle(&private(id, OWNER, "/start"), AT).await?;
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
            .await?;
        for (n, page) in [
            format!("m:{CHAT}:ai"),
            format!("m:{CHAT}:spam:link"),
            format!("m:{CHAT}:spam:more"),
        ]
        .iter()
        .enumerate()
        {
            let screen = screen_of(
                &e.handle(&private_click(id + 1 + n as i64, OWNER, page), AT)
                    .await?,
            );
            assert!(
                !screen.is_empty() && !screen.contains('…'),
                "{language} {page}: {screen}"
            );
        }
        let ai = screen_of(
            &e.handle(&private_click(id + 5, OWNER, &format!("m:{CHAT}:ai")), AT)
                .await?,
        );
        assert!(ai.contains("/ai"), "{ai}");
    }
    // A switch on the link sub-page saves (the page itself is shown by the
    // in-place preview path, not returned here).
    e.handle(
        &private_click(30, OWNER, &format!("f:{CHAT}:linkblock:notice:@spam/link")),
        AT,
    )
    .await?;
    let block: LinkBlockSettings = e.db.settings(&e.scope(CHAT), "linkblock").await?;
    assert!(block.notice);
    Ok(())
}

/// The revision the owners' page was drawn from (`ais:<revision>:…`).
fn page_revision(effects: &[Effect]) -> i64 {
    let screen = screen_of(effects);
    let start = screen.find("ais:").expect("an /ai page") + 4;
    screen[start..].split(':').next().unwrap().parse().unwrap()
}
async fn service(e: &Engine) -> Result<ServiceConfig> {
    Ok(ai::service_config(&e.db, &e.tenant).await?.0)
}

#[tokio::test]
async fn the_owners_fill_in_the_api_before_any_ai_part_runs() -> Result<()> {
    let (e, _) = setup(None).await?;
    // The page is the owners' own.
    assert!(e.handle(&private(1, ADMIN, "/ai"), AT).await.is_err());
    let page = e.handle(&private(2, OWNER, "/ai"), AT).await?;
    let screen = screen_of(&page);
    assert!(
        screen.contains("https://opencode.ai/zen") && screen.contains("未填"),
        "{screen}"
    );
    assert!(screen.contains("mimo-v2.6-flash-free"));
    // Nothing filled in: the switch does not turn on, nor does any group's.
    let rev = page_revision(&page);
    let effects = e
        .handle(&private_click(3, OWNER, &format!("ais:{rev}:on")), AT)
        .await?;
    // Acknowledged at pickup, so the refusal comes as a hint rather than a
    // second answer that would never show (09-28 按鈕提示).
    assert!(
        effects.iter().all(|x| x.method != "answerCallbackQuery")
            && effects.iter().any(|x| x.body["_after_send"]["hint"] == true
                && x.body["chat_id"] == OWNER
                && x.body["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("才能開啟總開關"))),
        "{effects:?}"
    );
    assert!(!service(&e).await?.enabled);
    e.db.put_settings(&e.scope(CHAT), "ai", &ai::Settings::default())
        .await?;
    // A refused switch restores the page and says why (D7); it stays off.
    let refused = e
        .handle(
            &private_click(4, OWNER, &format!("f:{CHAT}:ai:enabled")),
            AT,
        )
        .await;
    let group: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(!group.enabled, "{refused:?}");
    // The key: its message is deleted and blanked in the inbox, and only the
    // sealed form is stored.
    e.handle(&private_click(5, OWNER, &format!("ais:{rev}:key")), AT)
        .await?;
    let key = "dummy-dummy-dummy-3456";
    let update = private(6, OWNER, key);
    sqlx::query(&e.db.sql(
        "INSERT INTO inbox (tenant,update_id,body,state,received_at) VALUES (?,?,?,'done',?)",
    ))
    .bind(&e.tenant)
    .bind(6_i64)
    .bind(serde_json::to_string(&update)?)
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    let effects = e.handle(&update, AT).await?;
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 6)
    );
    let shown = screen_of(&effects);
    assert!(shown.contains("3456") && !shown.contains(key), "{shown}");
    let stored = service(&e).await?;
    assert!(!stored.key.is_empty() && !stored.key.contains("abcdef"));
    assert_eq!(e.ai.open(&e.tenant, &stored.key)?, key);
    let inbox: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM inbox WHERE tenant=? AND update_id=6"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(!inbox.contains(key) && inbox.contains("[redacted]"));
    // A malformed key is refused, and its message still deleted.
    let rev = page_revision(&effects);
    e.handle(&private_click(7, OWNER, &format!("ais:{rev}:key")), AT)
        .await?;
    let effects = e.handle(&private(8, OWNER, "short"), AT).await?;
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 8)
    );
    assert!(screen_of(&effects).contains("格式不對"));
    assert_eq!(service(&e).await?.key, stored.key);
    // Filled in: the switch turns on, then a group's AI review, then newcomers
    // are reviewed.
    let rev = page_revision(&effects);
    let effects = e
        .handle(&private_click(9, OWNER, &format!("ais:{rev}:on")), AT)
        .await?;
    assert!(service(&e).await?.enabled);
    e.handle(
        &private_click(10, OWNER, &format!("f:{CHAT}:ai:enabled")),
        AT,
    )
    .await?;
    let group: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(group.enabled);
    e.handle(&message(11, MEMBER, "first words"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    // The test asks every model once and says which answered: the click
    // queues it as a job beside the job lanes (09-29), which redraws the page.
    let rev = page_revision(&effects);
    let effects = e
        .handle(&private_click(12, OWNER, &format!("ais:{rev}:test")), AT)
        .await?;
    assert!(screen_of(&effects).contains("🧪 "));
    let report = probe_report(&e).await?;
    assert!(
        report.contains("✅ jev-1.13") && report.contains("❌ slow"),
        "{report}"
    );
    // Switched off: every AI part pauses.
    let effects = e
        .handle(&private_click(13, OWNER, &format!("ais:{rev}:off")), AT)
        .await?;
    e.handle(&message(14, 45, "new member"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    assert!(texts(&e.handle(&message(15, ADMIN, "测 buy now"), AT).await?).contains("尚未開啟"));
    // Clearing the key needs a confirmation and switches AI off for good.
    let rev = page_revision(&effects);
    e.handle(&private_click(16, OWNER, &format!("ais:{rev}:on")), AT)
        .await?;
    let rev = rev + 1;
    let confirm = e
        .handle(&private_click(17, OWNER, &format!("ais:{rev}:clear")), AT)
        .await?;
    assert!(screen_of(&confirm).contains("clearyes"));
    assert!(service(&e).await?.enabled);
    e.handle(
        &private_click(18, OWNER, &format!("ais:{rev}:clearyes")),
        AT,
    )
    .await?;
    let cleared = service(&e).await?;
    assert!(cleared.key.is_empty() && !cleared.enabled);
    Ok(())
}

#[tokio::test]
async fn addresses_and_models_are_checked_and_stale_pages_refused() -> Result<()> {
    let (e, _) = setup(None).await?;
    let page = e.handle(&private(1, OWNER, "/ai"), AT).await?;
    let rev = page_revision(&page);
    e.handle(&private_click(2, OWNER, &format!("ais:{rev}:base")), AT)
        .await?;
    assert!(
        e.handle(&private(3, OWNER, "ftp://example.com"), AT)
            .await
            .is_err()
    );
    let effects = e
        .handle(&private(4, OWNER, "https://openrouter.ai/api/"), AT)
        .await?;
    assert_eq!(service(&e).await?.base, "https://openrouter.ai/api");
    let rev = page_revision(&effects);
    e.handle(&private_click(5, OWNER, &format!("ais:{rev}:review")), AT)
        .await?;
    assert!(
        e.handle(&private(6, OWNER, "good-model, bad model"), AT)
            .await
            .is_err()
    );
    e.handle(
        &private(7, OWNER, "xiaomi/mimo-v2.6-flash， typesafe/jev-1.13"),
        AT,
    )
    .await?;
    assert_eq!(
        service(&e).await?.review_models,
        "xiaomi/mimo-v2.6-flash,typesafe/jev-1.13"
    );
    // A page drawn before the last change cannot change anything.
    assert!(
        e.handle(&private_click(8, OWNER, &format!("ais:{rev}:on")), AT)
            .await
            .is_err()
    );
    // Another bot (tenant) cannot open this one's sealed key.
    let sealed = e.ai.seal(&e.tenant, "sk-test-key-0000")?;
    assert!(e.ai.open("another-bot", &sealed).is_err());
    assert!(Service::default().seal(&e.tenant, "sk").is_err());
    Ok(())
}

// ---- 處置修正 (09-28): self-service rounds and the owner's door ------------------

/// A member muted by the AI review in CHAT, with no sum asked for yet.
async fn muted(e: &Engine, user: i64) -> Result<()> {
    sqlx::query(
        &e.db
            .sql("INSERT INTO ai_appeals (tenant,user_id,chat_id,created_at) VALUES (?,?,?,?)"),
    )
    .bind(&e.tenant)
    .bind(user)
    .bind(CHAT)
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}
/// The member's open sum: (answer, deadline, wrong answers so far).
async fn open_sum(e: &Engine, user: i64) -> Result<(i64, i64, i64)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT answer,expires_at,attempts FROM ai_appeals WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?)
}
/// Sums the member started in the current 24 hours.
async fn rounds(e: &Engine, user: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT rounds FROM appeal_limits WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?)
}
/// `/start appeal`, then three wrong answers, at `at`; the last answer's text.
async fn fail_three_times(e: &Engine, id: i64, at: i64) -> Result<String> {
    let started = texts(&e.handle(&private(id, MEMBER, "/start appeal"), at).await?);
    assert!(started.contains(" = ?"), "{started}");
    for n in 1..=2 {
        e.handle(&private(id + n, MEMBER, "0"), at).await?;
    }
    Ok(texts(&e.handle(&private(id + 3, MEMBER, "0"), at).await?))
}

#[tokio::test]
async fn appeal_rounds_are_limited_per_day_with_a_cooldown() -> Result<()> {
    let (e, _) = setup(None).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            appeal_rounds: 2,
            appeal_cooldown_minutes: 10,
            ..Default::default()
        },
    )
    .await?;
    muted(&e, MEMBER).await?;
    let failed = fail_three_times(&e, 1, AT).await?;
    assert!(
        failed.contains("答錯太多次") && failed.contains("10 分鐘") && failed.contains("還剩 1 輪"),
        "{failed}"
    );
    // At once: wait, and no new sum.
    let (answer, _, _) = open_sum(&e, MEMBER).await?;
    let wait = texts(
        &e.handle(&private(5, MEMBER, "/start appeal"), AT + 1)
            .await?,
    );
    assert!(wait.contains("⏳") && wait.contains("10 分鐘"), "{wait}");
    assert_eq!(open_sum(&e, MEMBER).await?.0, answer);
    // After the wait: the second and last round of the day. No wait in
    // minutes is promised then: asking again would only be refused.
    let failed = fail_three_times(&e, 10, AT + 601).await?;
    assert!(
        failed.contains("答錯太多次")
            && failed.contains("今天的自助解封次數已用完")
            && failed.contains("24 小時"),
        "{failed}"
    );
    assert!(!failed.contains("分鐘後可以再傳送"), "{failed}");
    let used = texts(
        &e.handle(&private(20, MEMBER, "/start appeal"), AT + 1202)
            .await?,
    );
    assert!(
        used.contains("今天的自助解封次數已用完") && used.contains("24 小時"),
        "{used}"
    );
    assert!(!used.contains(" = ?"));
    // A day after the first round, a new sum.
    let again = texts(
        &e.handle(&private(21, MEMBER, "/start appeal"), AT + 86_400 + 1)
            .await?,
    );
    assert!(again.contains(" = ?"), "{again}");
    assert_eq!(rounds(&e, MEMBER).await?, 1);
    Ok(())
}

#[tokio::test]
async fn asking_again_keeps_the_open_sums_tries() -> Result<()> {
    let (e, _) = setup(None).await?;
    muted(&e, MEMBER).await?;
    e.handle(&private(1, MEMBER, "/start appeal"), AT).await?;
    e.handle(&private(2, MEMBER, "0"), AT).await?;
    e.handle(&private(3, MEMBER, "0"), AT + 10).await?;
    let (first, deadline, tries) = open_sum(&e, MEMBER).await?;
    assert_eq!((deadline, tries), (AT + 180, 2));
    // Asked again: another sum, the same tries and deadline, not a new round.
    let text = texts(
        &e.handle(&private(4, MEMBER, "/start appeal"), AT + 20)
            .await?,
    );
    assert!(text.contains(" = ?") && text.contains("3 分鐘"), "{text}");
    let (second, deadline, tries) = open_sum(&e, MEMBER).await?;
    assert_eq!((deadline, tries), (AT + 180, 2));
    assert!((20..=178).contains(&first) && (20..=178).contains(&second));
    assert_eq!(rounds(&e, MEMBER).await?, 1);
    // The third wrong answer still ends the round.
    let text = texts(&e.handle(&private(5, MEMBER, "0"), AT + 30).await?);
    assert!(text.contains("答錯太多次"), "{text}");
    Ok(())
}

#[tokio::test]
async fn an_unanswered_sum_counts_as_a_failed_round() -> Result<()> {
    let (e, _) = setup(None).await?;
    muted(&e, MEMBER).await?;
    e.handle(&private(1, MEMBER, "/start appeal"), AT).await?;
    // Left unanswered past its three minutes: a failed round, the wait
    // counted from when it ran out.
    let wait = texts(
        &e.handle(&private(2, MEMBER, "/start appeal"), AT + 200)
            .await?,
    );
    assert!(wait.contains("⏳") && wait.contains("10 分鐘"), "{wait}");
    let again = texts(
        &e.handle(&private(3, MEMBER, "/start appeal"), AT + 180 + 601)
            .await?,
    );
    assert!(again.contains(" = ?"), "{again}");
    assert_eq!(rounds(&e, MEMBER).await?, 2);
    Ok(())
}

#[tokio::test]
async fn the_appeal_limits_take_any_value_in_range() -> Result<()> {
    let (e, _) = setup(None).await?;
    // Beside the presets, ✏️ takes 1–10 rounds and 1–1440 minutes.
    let page = screen_of(
        &e.handle(&private_click(1, OWNER, &format!("m:{CHAT}:ai")), AT)
            .await?,
    );
    for field in ["appeal_rounds", "appeal_cooldown_minutes"] {
        assert!(page.contains(&format!("\"f:{CHAT}:ai:{field}\"")), "{page}");
    }
    for (id, field, value) in [
        (2, "appeal_rounds", "7"),
        (4, "appeal_cooldown_minutes", "45"),
    ] {
        e.handle(
            &private_click(id, OWNER, &format!("f:{CHAT}:ai:{field}")),
            AT,
        )
        .await?;
        e.handle(&private(id + 1, OWNER, value), AT).await?;
    }
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(
        (settings.appeal_rounds, settings.appeal_cooldown_minutes),
        (7, 45)
    );
    // Out of range: refused, unchanged.
    e.handle(
        &private_click(6, OWNER, &format!("f:{CHAT}:ai:appeal_rounds")),
        AT,
    )
    .await?;
    assert!(e.handle(&private(7, OWNER, "11"), AT).await.is_err());
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(settings.appeal_rounds, 7);
    Ok(())
}

#[tokio::test]
async fn a_late_answer_tells_the_wait_that_is_left() -> Result<()> {
    let (e, _) = setup(None).await?;
    muted(&e, MEMBER).await?;
    e.handle(&private(1, MEMBER, "/start appeal"), AT).await?;
    // Answered long after the sum ran out, the ten-minute wait over too: a
    // new sum may be asked for at once (it used to say 1 minute).
    let late = AT + 180 + 700;
    let text = texts(&e.handle(&private(2, MEMBER, "0"), late).await?);
    assert!(
        text.contains("逾時") && text.contains("請重新傳送 /start appeal"),
        "{text}"
    );
    assert!(!text.contains("分鐘後"), "{text}");
    let again = texts(&e.handle(&private(3, MEMBER, "/start appeal"), late).await?);
    assert!(again.contains(" = ?"), "{again}");
    // Answered a minute after this one ran out: nine minutes are left.
    let text = texts(&e.handle(&private(4, MEMBER, "0"), late + 180 + 60).await?);
    assert!(
        text.contains("逾時") && text.contains("9 分鐘後") && text.contains("還剩 1 輪"),
        "{text}"
    );
    Ok(())
}

/// Link blocking on, so the door words mean something.
async fn lockdown(e: &Engine, door_who: &str) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            door_who: door_who.into(),
            ..Default::default()
        },
    )
    .await
}
async fn open_until(e: &Engine) -> Result<i64> {
    let block: LinkBlockSettings = e.db.settings(&e.scope(CHAT), "linkblock").await?;
    Ok(block.open_until)
}

#[tokio::test]
async fn only_the_owner_opens_the_door_unless_access_control_is_chosen() -> Result<()> {
    let (e, _) = setup(None).await?;
    lockdown(&e, "control").await?;
    // 授權名單 (1.1): an administrator the owner did not list may not open.
    gouer::bot::operators::remove(&e.db, &e.tenant, ADMIN).await?;
    let refused = e.handle(&message(1, ADMIN, "开门"), AT).await?;
    assert!(
        texts(&refused).contains("你沒有業主的授權，不能開門"),
        "{refused:?}"
    );
    assert_eq!(open_until(&e).await?, 0);
    // Listed: now they may.
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, AT).await?;
    let opened = e.handle(&message(2, ADMIN, "开门"), AT).await?;
    assert!(texts(&opened).contains("已開門"), "{opened:?}");
    assert_eq!(open_until(&e).await?, AT + 600);
    let recorded: Vec<(i64, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT user_id,body FROM audit_log WHERE tenant=? AND action='link_door'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, ADMIN);
    assert_eq!(
        serde_json::from_str::<Value>(&recorded[0].1)?,
        json!({"actor":ADMIN,"seconds":600})
    );
    // Back to the owner only: the administrator is refused again.
    lockdown(&e, "owner").await?;
    let refused = e.handle(&message(3, ADMIN, "开门"), AT).await?;
    assert!(texts(&refused).contains("只有業主可以開門"));
    Ok(())
}

#[tokio::test]
async fn opening_the_door_writes_only_its_deadline() -> Result<()> {
    let (e, _) = setup(None).await?;
    let scope = e.scope(CHAT);
    lockdown(&e, "control").await?;
    // The settings as a group message read them; meanwhile the owner, in
    // private chat, takes the door back and switches the open word off.
    let mut read: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    e.db.edit_settings(&scope, "linkblock", |mut value| {
        value["door_who"] = json!("owner");
        value["open_word"] = json!("");
        Ok(value)
    })
    .await?;
    e.link_door(&scope, OWNER, &mut read, Door::Open(600), AT)
        .await?;
    // The door opened without writing the stale settings back.
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(
        (
            block.open_until,
            block.door_who.as_str(),
            block.open_word.as_str()
        ),
        (AT + 600, "owner", "")
    );
    assert_eq!(read.open_until, AT + 600);
    Ok(())
}

#[tokio::test]
async fn the_door_is_capped_at_a_day_and_can_be_switched_off() -> Result<()> {
    let (e, _) = setup(None).await?;
    let scope = e.scope(CHAT);
    lockdown(&e, "owner").await?;
    for (id, text) in [(1, "开门 2d"), (2, "开门 25h")] {
        let effects = e.handle(&message(id, OWNER, text), AT).await?;
        assert!(texts(&effects).contains("開門最長 24 小時"), "{effects:?}");
        assert_eq!(open_until(&e).await?, 0);
    }
    e.handle(&message(3, OWNER, "开门 1d"), AT).await?;
    assert_eq!(open_until(&e).await?, AT + 86_400);
    e.handle(&message(4, OWNER, "关门"), AT + 10).await?;
    assert_eq!(open_until(&e).await?, 0);
    // 「-」 clears the open word: 开门 is ordinary chat, 关门 still works.
    e.handle(
        &private_click(5, OWNER, &format!("f:{CHAT}:linkblock:open_word")),
        AT,
    )
    .await?;
    e.handle(&private(6, OWNER, "-"), AT).await?;
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.open_word, "");
    assert!(
        e.handle(&message(7, OWNER, "开门"), AT + 20)
            .await?
            .is_empty()
    );
    assert_eq!(open_until(&e).await?, 0);
    let page = screen_of(
        &e.handle(&private_click(8, OWNER, &format!("m:{CHAT}:spam:link")), AT)
            .await?,
    );
    assert!(page.contains("未設定（開門已停用）"), "{page}");
    let closed = e.handle(&message(9, OWNER, "关门"), AT + 30).await?;
    assert!(texts(&closed).contains("已關門"));
    // The two words may not be the same, in either script.
    e.handle(
        &private_click(10, OWNER, &format!("f:{CHAT}:linkblock:open_word")),
        AT,
    )
    .await?;
    e.handle(&private(11, OWNER, "開門"), AT).await?;
    e.handle(
        &private_click(12, OWNER, &format!("f:{CHAT}:linkblock:close_word")),
        AT,
    )
    .await?;
    let error = e
        .handle(&private(13, OWNER, "开门"), AT)
        .await
        .expect_err("the same word");
    assert!(
        gouer::bot::editor::error_text(&error, "zh-CN")
            .unwrap_or_default()
            .contains("开门与关门关键词不能相同"),
        "{error}"
    );
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(
        (block.open_word.as_str(), block.close_word.as_str()),
        ("開門", "关门")
    );
    Ok(())
}

#[tokio::test]
async fn door_settings_are_for_whoever_operates_the_bot() -> Result<()> {
    // 10-01 (the owner's questionnaire): who opens the door and the open
    // word were the creator's alone; someone on 授權名單 changes them too.
    let (e, _) = setup(None).await?;
    let scope = e.scope(CHAT);
    e.handle(
        &private_click(1, ADMIN, &format!("s:{CHAT}:linkblock:door_who:control")),
        AT,
    )
    .await?;
    e.handle(
        &private_click(2, ADMIN, &format!("f:{CHAT}:linkblock:open_word")),
        AT,
    )
    .await?;
    e.handle(&private(3, ADMIN, "芝麻开门"), AT).await?;
    e.handle(
        &private_click(4, ADMIN, &format!("p:{CHAT}:linkblock:open_minutes:30")),
        AT,
    )
    .await?;
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(
        (
            block.door_who.as_str(),
            block.open_word.as_str(),
            block.open_minutes
        ),
        ("control", "芝麻开门", 30)
    );
    // A member still changes nothing.
    assert!(
        e.handle(
            &private_click(5, MEMBER, &format!("s:{CHAT}:linkblock:door_who:owner")),
            AT,
        )
        .await
        .is_err()
    );
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.door_who, "control");
    Ok(())
}

// ---- 整體審查 09-29 --------------------------------------------------------

/// A 驗證碼 waiting for `user` in `chat`, shown in their private chat at
/// `shown`.
async fn waiting_code(e: &Engine, chat: i64, user: i64, code: &str, shown: i64) -> Result<()> {
    let body = json!({"nonce":"n1","user":user,"destination":user,"join_request":false,
        "correct":0,"expires":AT + 300,"original_permissions":{},"timeout_ban":false,
        "mode":"captcha","answer":code,"shown_at":shown,"last_shown":shown});
    sqlx::query(&e.db.sql(
        "INSERT INTO verifications (tenant,chat_id,user_id,body,expires_at,state) VALUES (?,?,?,?,?,'pending')",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .bind(user)
    .bind(body.to_string())
    .bind(AT + 300)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}

/// The key typed after /ai comes in through the polling ingress, which
/// archives every update as received: it is blanked in the archive as in
/// the inbox, and the same update sent again is not taken for a conflict.
#[tokio::test]
async fn a_typed_key_is_blanked_in_the_archive_too() -> Result<()> {
    let (e, _) = setup(None).await?;
    // Bot identities are unique across tenants (the Postgres test database
    // persists): a fresh one each run.
    let source = (u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into()?)
        % 4_000_000_000_000_000
        + 1) as i64;
    gouer::ingress::bind_bot(&e.db, &e.tenant, source).await?;
    let page = e.handle(&private(1, OWNER, "/ai"), AT).await?;
    let rev = page_revision(&page);
    e.handle(&private_click(2, OWNER, &format!("ais:{rev}:key")), AT)
        .await?;
    let key = "sk-live-archived-7890";
    let raw = json!({"update_id":3,"message":{"message_id":3,"date":AT,
        "chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"Mem"},"text":key}});
    let batch = json!([raw]);
    gouer::ingress::store_batch(&e.db, &e.tenant, &batch, AT * 1000, Some(&e.access)).await?;
    let processed = runtime::process_pending(
        &e,
        &tokio::sync::Notify::new(),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await?;
    assert_eq!(processed, 1);
    assert_eq!(e.ai.open(&e.tenant, &service(&e).await?.key)?, key);
    for table in ["inbox", "update_archive"] {
        let body: String = sqlx::query_scalar(&e.db.sql(&format!(
            "SELECT body FROM {table} WHERE tenant=? AND update_id=3"
        )))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
        assert!(
            !body.contains(key) && body.contains("[redacted]"),
            "{table}: {body}"
        );
    }
    // The platform sending it again is the same update, not a conflict.
    assert_eq!(
        gouer::ingress::store_batch(&e.db, &e.tenant, &batch, AT * 1000, Some(&e.access)).await?,
        0
    );
    // A different update under the same number still is one (what was
    // typed can no longer be compared; the rest can).
    let mut other = raw.clone();
    other["message"]["from"]["id"] = json!(ADMIN);
    assert!(
        gouer::ingress::store_batch(
            &e.db,
            &e.tenant,
            &json!([other]),
            AT * 1000,
            Some(&e.access)
        )
        .await
        .is_err()
    );
    Ok(())
}

/// The owners' /ai input comes before a verification code waiting in the
/// private chat: the key is not taken for a wrong answer (nor, for 智慧,
/// sent to the AI judge), and the code is untouched.
#[tokio::test]
async fn a_key_typed_while_a_code_waits_goes_to_the_ai_page() -> Result<()> {
    let (e, _) = setup(None).await?;
    let page = e.handle(&private(1, OWNER, "/ai"), AT).await?;
    let rev = page_revision(&page);
    e.handle(&private_click(2, OWNER, &format!("ais:{rev}:key")), AT)
        .await?;
    // The code was shown after the key was asked for: the key still goes to
    // /ai.
    waiting_code(&e, CHAT, OWNER, "K7PQ", AT + 5).await?;
    let key = "sk-live-while-waiting";
    let effects = e.handle(&private(3, OWNER, key), AT + 6).await?;
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body["message_id"] == 3),
        "{effects:?}"
    );
    assert_eq!(e.ai.open(&e.tenant, &service(&e).await?.key)?, key);
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(OWNER)
    .fetch_one(&e.db.pool)
    .await?;
    let waiting: Value = serde_json::from_str(&body)?;
    assert_eq!(
        (
            waiting["attempts"].as_i64().unwrap_or(0),
            waiting["wrong_total"].as_i64().unwrap_or(0)
        ),
        (0, 0),
        "{waiting}"
    );
    // With no input open, the code is answered as before.
    let effects = e.handle(&private(4, OWNER, "K7PQ"), AT + 7).await?;
    let state: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(OWNER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_ne!(state, "pending", "{effects:?}");
    Ok(())
}

/// 本地記憶庫 (09-30): a review model's sure verdict teaches the memory; the
/// next newcomer's like message is removed at once from it, no AI asked, the
/// card naming the memory and what matched; the review models are shown the
/// memory's latest ads; the card goes after 60 seconds.
#[tokio::test]
async fn a_sure_review_teaches_the_memory_which_then_strikes_first() -> Result<()> {
    let ad = "跑分代收 日入8000 私聊";
    let models = fake(&[(ad, 0.5)], &[("fast", true, 90)]);
    let (e, _) = setup(Some(models.clone())).await?;
    e.handle(&message(1, MEMBER, ad), AT).await?;
    let effects = run_reviews(&e).await?;
    let card = texts(&effects);
    assert!(
        card.contains("學習: 已記進本地記憶庫") && card.contains("本卡片 60 秒後自動刪除"),
        "{card}"
    );
    let posted = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert_eq!(posted.body["_after_send"]["delete_after"], 60);
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));

    // Another newcomer's like ad: removed at once, nothing queued.
    let queued = review_jobs(&e).await?.len();
    let struck = e
        .handle(&message(2, 45, "兼職 跑分 代收 日入8000 加我"), AT)
        .await?;
    assert_eq!(
        methods(&struck),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    let card = texts(&struck);
    assert!(
        card.contains("本地記憶庫攔截")
            && card.contains("命中: 跑分+代收+日入8000")
            && card.contains("本地記憶庫 (0.0s)"),
        "{card}"
    );
    assert_eq!(review_jobs(&e).await?.len(), queued);

    // The next review shows the models the memory's ads.
    e.handle(&message(3, 46, "今晚一起吃饭吗"), AT).await?;
    run_reviews(&e).await?;
    let shown = models.examples.lock().unwrap().join("|");
    assert!(shown.contains("样本「跑分+代收+日入8000」"), "{shown}");
    Ok(())
}

/// 本地記憶庫 (09-30): 「✅ 判定正确」 teaches what the ad says even when the
/// review did not; 「↩️ 误判解禁」 takes it out and keeps the text exempt, so
/// the next newcomer's copy is left alone (10-05: until then it went to the
/// AI instead, which removed it again).
#[tokio::test]
async fn an_administrators_confirm_teaches_and_unmute_takes_it_back() -> Result<()> {
    let ad = "限时福利 进群领取免费红包 名额有限";
    let (e, _) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, ad), AT).await?;
    // Screening alone decided it: nothing learned.
    assert!(!texts(&run_reviews(&e).await?).contains("學習"));
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    let confirmed = e.handle(&click(2, ADMIN, "ai:ok:42"), AT).await?;
    assert!(texts(&confirmed).contains("已記進本地記憶庫"));
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));
    let struck = e.handle(&message(3, 45, ad), AT).await?;
    assert!(texts(&struck).contains("本地記憶庫攔截"));
    let freed = e.handle(&click(4, ADMIN, "ai:free:45"), AT).await?;
    assert!(texts(&freed).contains("記為誤判"));
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));
    let queued = review_jobs(&e).await?.len();
    assert!(e.handle(&message(5, 46, ad), AT).await?.is_empty());
    assert_eq!(review_jobs(&e).await?.len(), queued);
    Ok(())
}

/// The owners' AI switch stops the memory too (10-01, the user: 「跟著總開
/// 關停」): with it off, a message the memory knows is left alone.
#[tokio::test]
async fn the_owners_switch_stops_the_memory_too() -> Result<()> {
    let ad = "跑分代收 日入8000 私聊";
    let (e, _) = setup(Some(fake(&[(ad, 0.5)], &[("fast", true, 90)]))).await?;
    e.handle(&message(1, MEMBER, ad), AT).await?;
    run_reviews(&e).await?;
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));
    let mut config = service(&e).await?;
    config.enabled = false;
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await?;
    let queued = review_jobs(&e).await?.len();
    assert!(e.handle(&message(2, 45, ad), AT).await?.is_empty());
    assert_eq!(review_jobs(&e).await?.len(), queued);
    // On again: the memory strikes.
    config.enabled = true;
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await?;
    assert!(texts(&e.handle(&message(3, 46, ad), AT).await?).contains("本地記憶庫攔截"));
    Ok(())
}

/// 「测」 alone in reply to a message reviews that message (09-30: the user
/// replied 「測」 and nothing came); 「測」 counts as 「测」; a reply to a
/// message without text says how to test; 「测」 alone, not a reply, is chat.
#[tokio::test]
async fn a_test_word_in_reply_reviews_the_replied_message() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    let replying = |id: i64, word: &str, replied: Value| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"Admin"},
            "text":word,"reply_to_message":replied}}))
        .unwrap()
    };
    let replied = json!({"message_id":7,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":MEMBER,"first_name":"Mem"},"text":"buy now"});
    assert!(e.handle(&replying(1, "測", replied), AT).await?.is_empty());
    // The replied message's words were reviewed (since 10-13 the answer is
    // the ban's card where the AI finds an ad: the tests further down).
    let report = texts(&run_reviews(&e).await?);
    assert!(report.contains("95%"), "{report}");
    assert!(
        e.handle(&message(2, ADMIN, "測 buy now"), AT)
            .await?
            .is_empty()
    );
    assert!(texts(&run_reviews(&e).await?).contains("AI 審核測試"));
    let bare = json!({"message_id":8,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":MEMBER,"first_name":"Mem"}});
    let told = e.handle(&replying(3, "测", bare), AT).await?;
    assert!(
        texts(&told).contains("請回覆有文字的訊息"),
        "{}",
        texts(&told)
    );
    let jobs = review_jobs(&e).await?.len();
    e.handle(&message(4, ADMIN, "测"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), jobs);
    Ok(())
}

#[test]
fn the_memory_learns_telltale_words_or_the_text_and_normalizes() {
    // Two telltale words or more: kept as words, in any order.
    assert_eq!(
        memory::pattern("代收 跑分 日入 8000，私聊").map(|(p, _)| p),
        Some("代收+跑分+日入 8000".into())
    );
    // One telltale word alone is not kept: the text's start is.
    assert_eq!(
        memory::pattern("查档找我 专业快速 价格优惠").map(|(p, _)| p),
        Some("查档找我 专业快速 价格优惠".into())
    );
    // Too short or too long teaches nothing.
    assert_eq!(memory::pattern("加我"), None);
    assert_eq!(memory::pattern(&"广告".repeat(30)), None);
    // Invisible characters out, o beside digits as 0, 繁→簡, lower case.
    assert_eq!(
        memory::normalize("日入8OO0\u{200b}  跑分 APP"),
        "日入8000 跑分 app"
    );
    assert_eq!(memory::normalize("跑分代收"), "跑分代收");
}

// ---- 10-01: the owner's questionnaire --------------------------------------

#[tokio::test]
async fn each_group_keeps_its_own_appeal() -> Result<()> {
    // It was one per member: a mute in another group, or an administrator's
    // 放行 there, dropped this group's.
    let (e, _) = setup(None).await?;
    const OTHER: i64 = -1002;
    muted(&e, MEMBER).await?;
    sqlx::query(
        &e.db
            .sql("INSERT INTO ai_appeals (tenant,user_id,chat_id,created_at) VALUES (?,?,?,?)"),
    )
    .bind(&e.tenant)
    .bind(MEMBER)
    .bind(OTHER)
    .bind(AT + 1)
    .execute(&e.db.pool)
    .await?;
    let chats = || async {
        let rows: Vec<i64> = sqlx::query_scalar(&e.db.sql(
            "SELECT chat_id FROM ai_appeals WHERE tenant=? AND user_id=? ORDER BY chat_id DESC",
        ))
        .bind(&e.tenant)
        .bind(MEMBER)
        .fetch_all(&e.db.pool)
        .await?;
        anyhow::Ok(rows)
    };
    assert_eq!(chats().await?, [CHAT, OTHER]);
    gouer::moderation::ai::forget_appeal(&e, OTHER, MEMBER).await?;
    assert_eq!(chats().await?, [CHAT]);
    Ok(())
}

#[tokio::test]
async fn a_private_input_prompt_names_its_group() -> Result<()> {
    // One prompt is open per member whichever group it is for, so the
    // prompt says which group what is typed next goes to.
    let (e, _) = setup(None).await?;
    let prompt = e
        .handle(
            &private_click(1, OWNER, &format!("f:{CHAT}:linkblock:open_word")),
            AT,
        )
        .await?;
    assert!(texts(&prompt).contains("正在設置："), "{prompt:?}");
    // A click that opens no prompt is left as it is.
    let page = e
        .handle(&private_click(2, OWNER, &format!("m:{CHAT}:linkblock")), AT)
        .await?;
    assert!(!texts(&page).contains("正在設置："), "{page:?}");
    Ok(())
}

// ---- 10-02: an edited message is reviewed too ------------------------------

/// MEMBER's edit of message `target` into `text`, made at AT.
fn edit(id: i64, target: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"edited_message":{"message_id":target,"date":AT,"edit_date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Mem<ber"},"text":text}})).unwrap()
}
/// Run every queued job; the effects the reviews of edits queued, in order.
async fn run_edit_reviews(e: &Engine) -> Result<Vec<Effect>> {
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        runtime::execute_job_at(e, &job, AT).await?;
    }
    let mut effects = vec![];
    for id in review_jobs(e).await? {
        if !id.contains(":e") {
            continue;
        }
        let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{id}:%"))
        .fetch_all(&e.db.pool)
        .await?;
        for body in bodies {
            effects.push(serde_json::from_str(&body)?);
        }
    }
    Ok(effects)
}

/// The user 10-02: 「先發一句正常話、再編輯成廣告，AI 永遠看不到」. A
/// newcomer's edit is reviewed as a new message is: removed, the member
/// muted, the card and the record saying it was an edit.
#[tokio::test]
async fn an_edit_into_an_ad_is_reviewed_and_removed() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("hello", 0.1), ("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "hello"), AT).await?;
    assert!(run_reviews(&e).await?.is_empty());
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method != "deleteMessage")
    );
    // The edit queues its own review and the message stays meanwhile.
    assert!(
        e.handle(&edit(2, 1, MEMBER, "buy now"), AT)
            .await?
            .is_empty()
    );
    assert_eq!(review_jobs(&e).await?.len(), 2);
    let effects = run_edit_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    let sent: Vec<(String, Value)> = api.calls.lock().unwrap().clone();
    assert!(
        sent.iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 1)
    );
    assert!(
        sent.iter()
            .any(|(m, b)| m == "restrictChatMember" && b["user_id"] == MEMBER)
    );
    let card = texts(&effects);
    assert!(
        card.contains("95%") && card.contains("內容（編輯後）: 「buy now」"),
        "{card}"
    );
    let record: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='ai_blocked'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let record: Value = serde_json::from_str(&record)?;
    assert_eq!(
        (&record["edited"], &record["message"]),
        (&json!(true), &json!(1))
    );
    Ok(())
}

/// One review per message and text: an "edit" that left the reviewed text as
/// it was (a reaction, a link preview), the same edit delivered again, or an
/// edit back to the first text, queues nothing.
#[tokio::test]
async fn an_edit_that_changes_nothing_reviewed_queues_nothing() -> Result<()> {
    let (e, _) = setup(Some(fake(&[], &[]))).await?;
    e.handle(&message(1, MEMBER, "hello"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    e.handle(&edit(2, 1, MEMBER, "hello"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    e.handle(&edit(3, 1, MEMBER, "hello there"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 2);
    e.handle(&edit(4, 1, MEMBER, "hello there"), AT).await?;
    e.handle(&edit(5, 1, MEMBER, "hello"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 2);
    // A third text is a third review.
    e.handle(&edit(6, 1, MEMBER, "hello again"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 3);
    // A message that had no words (nothing was queued for it) and gets some.
    let mut picture = message(7, MEMBER, "");
    let sent = picture.message.as_mut().unwrap();
    sent.text = None;
    sent.extra.insert("photo".into(), json!([{"file_id":"p"}]));
    e.handle(&picture, AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 3);
    e.handle(&edit(8, 7, MEMBER, "now with words"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 4);
    Ok(())
}

/// Whoever is not reviewed is not reviewed when editing either; nor is an
/// edit whose removal could no longer be sent (five minutes from the edit).
#[tokio::test]
async fn edits_outside_the_review_are_left_alone() -> Result<()> {
    let (e, _) = setup(Some(fake(&[], &[]))).await?;
    // An administrator's.
    e.handle(&message(1, ADMIN, "admin text"), AT).await?;
    e.handle(&edit(2, 1, ADMIN, "buy now"), AT).await?;
    assert!(review_jobs(&e).await?.is_empty());
    // An established member's: six messages, the join never seen.
    for id in 3..=8 {
        e.handle(&message(id, 43, "chat"), AT).await?;
    }
    let before = review_jobs(&e).await?.len();
    e.handle(&edit(9, 3, 43, "buy now"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    // A newcomer's, made too long ago, or met too late to act on.
    e.handle(&message(10, MEMBER, "hello"), AT).await?;
    let before = review_jobs(&e).await?.len();
    let mut old = edit(11, 10, MEMBER, "buy now");
    old.edited_message.as_mut().unwrap().edit_date = Some(AT - 400);
    e.handle(&old, AT).await?;
    e.handle(&edit(12, 10, MEMBER, "buy now"), AT + 295).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    // Still in time: queued.
    e.handle(&edit(13, 10, MEMBER, "buy now"), AT + 280).await?;
    assert_eq!(review_jobs(&e).await?.len(), before + 1);
    // The group's switch off: nothing.
    e.db.put_settings(&e.scope(CHAT), "ai", &ai::Settings::default())
        .await?;
    e.handle(&edit(14, 10, MEMBER, "buy more"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before + 1);
    Ok(())
}

/// A verdict is shared for a minute by texts with the same first 64
/// characters; an edit that keeps them and adds an ad after is asked anew.
#[tokio::test]
async fn an_edit_keeping_its_first_characters_is_judged_anew() -> Result<()> {
    let harmless = "x".repeat(70);
    let ad = format!("{harmless} buy now");
    let models = fake(&[(harmless.as_str(), 0.1), (ad.as_str(), 0.95)], &[]);
    let (e, _) = setup(Some(models.clone())).await?;
    e.handle(&message(1, MEMBER, &harmless), AT).await?;
    assert!(run_reviews(&e).await?.is_empty());
    e.handle(&edit(2, 1, MEMBER, &ad), AT).await?;
    let effects = run_edit_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert!(
        models
            .asked
            .lock()
            .unwrap()
            .contains(&format!("screen:{ad}"))
    );
    Ok(())
}

/// An edit into an ad the memory knows: its review finds it there, no model
/// asked, the card naming what matched; the same edit again is not acted on
/// twice.
#[tokio::test]
async fn an_edit_the_memory_knows_is_removed_without_asking_the_models() -> Result<()> {
    let ad = "跑分代收 日入8000 私聊";
    let models = fake(&[("hello", 0.1)], &[]);
    let (e, _) = setup(Some(models.clone())).await?;
    memory::learn(&e.db, &e.tenant, ad, "跑分广告", "admin", AT).await?;
    e.handle(&message(1, MEMBER, "hello"), AT).await?;
    run_reviews(&e).await?;
    assert!(e.handle(&edit(2, 1, MEMBER, ad), AT).await?.is_empty());
    assert!(e.handle(&edit(3, 1, MEMBER, ad), AT).await?.is_empty());
    assert_eq!(review_jobs(&e).await?.len(), 2);
    let effects = run_edit_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    let card = texts(&effects);
    assert!(
        card.contains("本地記憶庫攔截")
            && card.contains("命中: 跑分+代收+日入8000")
            && card.contains("內容（編輯後）"),
        "{card}"
    );
    assert!(
        models
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|asked| !asked.contains("跑分"))
    );
    Ok(())
}

// ---- 10-02: every member reviewed ------------------------------------------

/// The settings page a click drew: among the effects, or sent ahead of the
/// change it shows (engine::change_shown_first).
fn drawn(effects: &[Effect], api: &Api) -> String {
    let screen = screen_of(effects);
    if !screen.is_empty() {
        return screen;
    }
    api.calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(method, body)| method == "editMessageText" && body.get("reply_markup").is_some())
        .map(|(_, body)| body.to_string())
        .unwrap_or_default()
}

/// The user 10-02: 「每一則都要測」「這個功能也是需要開關的」. With 審核對象
/// set to 所有成員 an established member's messages and edits are reviewed
/// as a newcomer's are; administrators still are not.
#[tokio::test]
async fn the_everyone_switch_reviews_established_members_too() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("chat", 0.1), ("buy now", 0.95)], &[]))).await?;
    // Six messages, the join never seen: established, and left alone.
    for id in 1..=6 {
        e.handle(&message(id, 43, "chat"), AT).await?;
    }
    let before = review_jobs(&e).await?.len();
    e.handle(&message(7, 43, "buy now"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before);
    // 所有成員, chosen on the page: said so there, the newcomer rows gone.
    let page = e
        .handle(
            &private_click(8, OWNER, &format!("s:{CHAT}:ai:everyone:true")),
            AT,
        )
        .await?;
    let screen = drawn(&page, &api);
    assert!(
        screen.contains("所有成員（管理員除外）") && screen.contains("✅ 所有成員"),
        "{screen}"
    );
    assert!(!screen.contains("ai:newbie_days"), "{screen}");
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(settings.everyone && settings.reviews_everyone());
    // The established member's ad now: reviewed, removed, the member muted.
    e.handle(&message(9, 43, "buy now"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), before + 1);
    run_reviews(&e).await?;
    let sent: Vec<(String, Value)> = api.calls.lock().unwrap().clone();
    assert!(
        sent.iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 9)
    );
    assert!(
        sent.iter()
            .any(|(m, b)| m == "restrictChatMember" && b["user_id"] == 43)
    );
    // Their edits too.
    e.handle(&message(10, 43, "chat"), AT).await?;
    let queued = review_jobs(&e).await?.len();
    e.handle(&edit(11, 10, 43, "chat, edited"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), queued + 1);
    // Administrators are never reviewed.
    e.handle(&message(12, ADMIN, "buy now"), AT).await?;
    e.handle(&edit(13, 12, ADMIN, "buy more"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), queued + 1);
    Ok(())
}

/// Both newcomer settings off said "every member" before the switch: it
/// still does and the page shows 所有成員 chosen; choosing 僅新人 then puts
/// the newcomer defaults back, so that it means something.
#[tokio::test]
async fn both_newcomer_settings_off_still_review_everyone() -> Result<()> {
    let (e, api) = setup(Some(fake(&[], &[]))).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            newbie_days: 0,
            newbie_messages: 0,
            ..Default::default()
        },
    )
    .await?;
    for id in 1..=7 {
        e.handle(&message(id, 43, "chat"), AT).await?;
    }
    assert_eq!(review_jobs(&e).await?.len(), 7);
    let page = e
        .handle(&private_click(8, OWNER, &format!("m:{CHAT}:ai")), AT)
        .await?;
    let screen = drawn(&page, &api);
    assert!(
        screen.contains("✅ 所有成員") && !screen.contains("ai:newbie_days"),
        "{screen}"
    );
    let page = e
        .handle(
            &private_click(9, OWNER, &format!("s:{CHAT}:ai:everyone:false")),
            AT,
        )
        .await?;
    let screen = drawn(&page, &api);
    assert!(
        screen.contains("✅ 僅新人") && screen.contains("ai:newbie_days"),
        "{screen}"
    );
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(
        (
            settings.everyone,
            settings.newbie_days,
            settings.newbie_messages
        ),
        (false, 3, 5)
    );
    // The established member is left alone again.
    e.handle(&message(10, 43, "chat"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 7);
    // 僅新人 with newcomer settings of the group's own: they are kept.
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            everyone: true,
            newbie_days: 7,
            newbie_messages: 0,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &private_click(11, OWNER, &format!("s:{CHAT}:ai:everyone:false")),
        AT,
    )
    .await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(
        (
            settings.everyone,
            settings.newbie_days,
            settings.newbie_messages
        ),
        (false, 7, 0)
    );
    Ok(())
}

// ---- 10-02: finished reviews go after a day; the day's use on the pages ----

/// The user 10-02: 「舊的判定一天後就刪掉」. A finished review goes a day
/// after, with the text it carries; what it queued (the removal, the mute,
/// the card) and a review still waiting stay. An edit made once the first
/// review is gone is reviewed again, whatever it says.
#[tokio::test]
async fn finished_reviews_go_after_a_day() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("hello", 0.1), ("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "hello"), AT).await?;
    e.handle(&message(2, 45, "buy now"), AT).await?;
    assert!(!run_reviews(&e).await?.is_empty());
    // One still waiting.
    e.handle(&message(3, 46, "not reviewed yet"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 3);
    let sends = || async {
        let count: i64 = sqlx::query_scalar(
            &e.db
                .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='telegram'"),
        )
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
        anyhow::Ok(count)
    };
    let sent = sends().await?;
    // Not yet a day.
    assert_eq!(ai::prune(&e.db, &e.tenant, AT + ai::KEEP_SECONDS).await?, 0);
    assert_eq!(review_jobs(&e).await?.len(), 3);
    // A day after: the two finished ones go, nothing else.
    assert_eq!(
        ai::prune(&e.db, &e.tenant, AT + ai::KEEP_SECONDS + 1).await?,
        2
    );
    let left = review_jobs(&e).await?;
    assert!(left.len() == 1 && left[0].ends_with(":3"), "{left:?}");
    assert_eq!(sends().await?, sent);
    // The scheduler clears on its rounds: the third, once finished and a day old.
    run_reviews(&e).await?;
    runtime::schedule_once(&e, AT + 2 * ai::KEEP_SECONDS).await?;
    assert!(review_jobs(&e).await?.is_empty());
    // The first review being gone, an edit saying the same is reviewed again.
    let late = AT + 2 * ai::KEEP_SECONDS;
    let mut same = edit(4, 1, MEMBER, "hello");
    same.edited_message.as_mut().unwrap().edit_date = Some(late);
    e.handle(&same, late).await?;
    let left = review_jobs(&e).await?;
    assert!(left.len() == 1 && left[0].contains(":1:e"), "{left:?}");
    Ok(())
}

/// The user 10-02: 「每日用量也順便顯示在頁面上」. The group's page and the
/// owners' /ai count the day's reviews (new messages, edits and trials) and
/// its removals.
#[tokio::test]
async fn the_pages_show_the_days_use() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("hello", 0.1), ("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "hello"), AT).await?;
    e.handle(&edit(2, 1, MEMBER, "hello there"), AT).await?;
    e.handle(&message(3, 45, "buy now"), AT).await?;
    e.handle(&message(4, ADMIN, "测 hello"), AT).await?;
    run_reviews(&e).await?;
    let now = gouer::db::now();
    assert_eq!(
        ai::today(&e.db, &e.tenant, Some(CHAT), now).await?,
        ai::Today {
            reviewed: 4,
            removed: 1
        }
    );
    assert_eq!(
        ai::today(&e.db, &e.tenant, Some(-1002), now).await?,
        ai::Today::default()
    );
    assert_eq!(
        ai::today(&e.db, &e.tenant, None, now).await?,
        ai::Today {
            reviewed: 4,
            removed: 1
        }
    );
    let page = e
        .handle(&private_click(5, OWNER, &format!("m:{CHAT}:ai")), AT)
        .await?;
    let screen = drawn(&page, &api);
    assert!(
        screen.contains("今日用量：送審 4 則")
            && screen.contains("攔截 1 則")
            && screen.contains("保留一天後刪除"),
        "{screen}"
    );
    let owners = texts(&e.handle(&private(6, OWNER, "/ai"), AT).await?);
    assert!(owners.contains("今日送審 4 則、攔截 1 則"), "{owners}");
    Ok(())
}

// ---- 10-05: the owner's report, and what follows a score --------------------

/// Run the deadlines of the self-service sum that are due at `at`, and the
/// mutes they queue; how many jobs ran.
async fn run_deadlines(e: &Engine, at: i64) -> Result<usize> {
    let prefix = format!("{}:aiappeal:", e.tenant);
    let mut ran = 0;
    loop {
        let jobs = e.db.claim_prefixed_jobs(&e.tenant, &prefix, at).await?;
        if jobs.is_empty() {
            return Ok(ran);
        }
        for job in jobs {
            runtime::execute_job_at(e, &job, at).await?;
            ran += 1;
        }
    }
}
/// The mutes sent to the platform for `user`, as it received them.
fn mutes_sent(api: &Api, user: i64) -> Vec<Value> {
    api.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, body)| {
            method == "restrictChatMember"
                && body["user_id"] == user
                && body["permissions"]["can_send_messages"] == false
        })
        .map(|(_, body)| body.clone())
        .collect()
}
/// The platform reports `user` as muted (the default member here carries no
/// permissions, which reads as not muted).
fn platform_mutes(api: &Api, user: i64) {
    api.members.lock().unwrap().insert(
        user,
        json!({"status":"restricted","is_member":true,"can_send_messages":false,
            "until_date":AT + 365 * 86400,"user":{"id":user}}),
    );
}
async fn appeals(e: &Engine, user: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM ai_appeals WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?)
}

/// The owner 10-05: 「解除了 不记忆本地词库还是封」. A text the review models
/// gave no answer to is removed on its screening score; an administrator
/// frees it as mistaken; the same words come again and go to nobody, the
/// models included. A trial says the text is freed. Another text is reviewed
/// as ever, and a short freed text spares only itself.
#[tokio::test]
async fn a_text_freed_as_mistaken_is_not_reviewed_again() -> Result<()> {
    let ad = "国庆快乐呀 全场8折优惠送福利~ 老客户专享 本周末截止 欢迎咨询";
    let models = fake(&[(ad, 0.75), ("加我", 0.75)], &[]);
    let (e, _) = setup(Some(models.clone())).await?;
    e.handle(&message(1, MEMBER, ad), AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(methods(&effects), vec!["deleteMessage", "sendMessage"]);
    let card = texts(&effects);
    assert!(
        card.contains("75%") && card.contains("依初篩分數判定"),
        "{card}"
    );
    let freed = texts(&e.handle(&click(2, ADMIN, "ai:free:42"), AT).await?);
    assert!(freed.contains("相同內容不再送審、不再攔截"), "{freed}");

    // The same words again, and with more after them: nothing is queued,
    // the models are not asked, nothing is removed.
    let queued = review_jobs(&e).await?.len();
    let asked = models.asked.lock().unwrap().len();
    assert!(e.handle(&message(3, MEMBER, ad), AT).await?.is_empty());
    assert!(
        e.handle(&message(4, 45, &format!("{ad} 详情私聊")), AT)
            .await?
            .is_empty()
    );
    assert_eq!(review_jobs(&e).await?.len(), queued);
    // An edit into the freed words queues its job, which asks nobody.
    e.handle(&message(5, 46, "hello there"), AT).await?;
    run_reviews(&e).await?;
    let asked_before_edit = models.asked.lock().unwrap().len();
    e.handle(&edit(6, 5, 46, ad), AT).await?;
    assert!(run_edit_reviews(&e).await?.is_empty());
    assert_eq!(models.asked.lock().unwrap().len(), asked_before_edit);
    assert!(asked_before_edit > asked, "the other text was reviewed");
    // A trial says the text is freed, and asks nobody either.
    e.handle(&message(7, ADMIN, &format!("测 {ad}")), AT)
        .await?;
    let report = texts(&run_reviews(&e).await?);
    assert!(
        report.contains("正常（不送審）") && report.contains("記為誤判"),
        "{report}"
    );
    assert_eq!(models.asked.lock().unwrap().len(), asked_before_edit);

    // A short freed text spares only itself: inside a longer message it
    // says nothing about the rest.
    e.handle(&message(8, 47, "加我"), AT).await?;
    run_reviews(&e).await?;
    e.handle(&click(9, ADMIN, "ai:free:47"), AT).await?;
    let queued = review_jobs(&e).await?.len();
    e.handle(&message(10, 47, "加我"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), queued);
    e.handle(&message(11, 48, "加我微信 日入8000"), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), queued + 1);
    Ok(())
}

/// The owner 10-05: 「他没管理 但是有头衔」, and removed all the same; the
/// user, the same day: 「預設有頭銜就不審核…預設啟用」. A member carrying
/// Telegram's own title is met neither by the memory nor by the models, in a
/// group whose settings were kept before there was this one too; a group
/// that turns 有頭銜不審核 off has them reviewed as anyone.
#[tokio::test]
async fn titled_members_are_spared_unless_the_group_reviews_them() -> Result<()> {
    let ad = "跑分代收 日入8000 私聊";
    let (e, _) = setup(Some(fake(&[(ad, 0.5)], &[("fast", true, 90)]))).await?;
    let titled = |id: i64, from: i64| {
        let mut update = message(id, from, ad);
        update
            .message
            .as_mut()
            .unwrap()
            .extra
            .insert("sender_tag".into(), json!("认证"));
        update
    };
    assert!(ai::Settings::default().skip_titled);
    // Settings kept before the switch existed read as on.
    e.db.put_settings(&e.scope(CHAT), "ai", &json!({"enabled":true}))
        .await?;
    let stored: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(stored.enabled && stored.skip_titled);
    // On: a titled member's message is left alone, by the tag on the
    // message or by the title on the member's record.
    assert!(e.handle(&titled(1, MEMBER), AT).await?.is_empty());
    e.lookups.put_member(
        CHAT,
        47,
        json!({"status":"member","tag":"VIP","user":{"id":47}}),
        AT,
    );
    assert!(e.handle(&message(2, 47, ad), AT).await?.is_empty());
    assert!(review_jobs(&e).await?.is_empty());
    // Without a title: reviewed, and the sure review teaches the memory.
    e.handle(&message(3, 45, ad), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), 1);
    assert!(texts(&run_reviews(&e).await?).contains("AI 攔截廣告"));
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));
    // The memory passes a titled member by too, and strikes anyone else.
    assert!(e.handle(&titled(4, 46), AT).await?.is_empty());
    assert!(texts(&e.handle(&message(5, 48, ad), AT).await?).contains("本地記憶庫攔截"));

    // Off: a titled member is reviewed as anyone.
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            skip_titled: false,
            ..Default::default()
        },
    )
    .await?;
    assert!(texts(&e.handle(&titled(6, 49), AT).await?).contains("本地記憶庫攔截"));
    Ok(())
}

/// The user 10-05: 「誤判的取消按鈕要加一下」. The card a verdict was marked a
/// mistake on carries 「↪️ 取消誤判」; so does the report of a trial of a
/// freed text, for when the card is gone. Taken back, the same words are
/// reviewed again; only whoever may operate the bot takes a mark back, and a
/// mark taken back before says so.
#[tokio::test]
async fn a_mistake_mark_can_be_taken_back() -> Result<()> {
    let ad = "国庆快乐呀 全场8折优惠送福利~ 老客户专享 本周末截止 欢迎咨询";
    let other = "新店开业大酬宾 充值满一百送五十 仅限本周 先到先得哦";
    let both = format!("{ad} {other}");
    let models = fake(&[(ad, 0.75), (other, 0.75), (&both, 0.75)], &[]);
    let (e, _) = setup(Some(models.clone())).await?;
    let button = |effect: &Effect| -> (String, String) {
        let keyboard = effect.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .expect("a keyboard");
        assert_eq!(keyboard.len(), 1, "{keyboard:?}");
        (
            keyboard[0][0]["text"].as_str().unwrap().to_owned(),
            keyboard[0][0]["callback_data"].as_str().unwrap().to_owned(),
        )
    };
    e.handle(&message(1, MEMBER, ad), AT).await?;
    run_reviews(&e).await?;
    // 「↩️ 誤判解禁」 leaves the card one button: the way back.
    let freed = e.handle(&click(2, ADMIN, "ai:free:42"), AT).await?;
    assert_eq!(freed[1].method, "editMessageText");
    let (label, undo) = button(&freed[1]);
    assert!(label.contains("取消誤判"), "{label}");
    assert!(undo.starts_with("ai:undo:") && undo.len() <= 64, "{undo}");
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));
    // Not for a member.
    let refused = e.handle(&click(3, 43, &undo), AT).await?;
    assert_eq!(methods(&refused), vec!["answerCallbackQuery"]);
    assert_eq!(refused[0].body["show_alert"], true);
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));
    // Taken back: the card says who and loses the button, and the member
    // is not muted again.
    let undone = e.handle(&click(4, ADMIN, &undo), AT).await?;
    assert_eq!(
        methods(&undone),
        vec!["answerCallbackQuery", "editMessageText"]
    );
    assert!(
        undone[1].body["text"]
            .as_str()
            .unwrap()
            .contains("已取消誤判記錄，相同內容會再送審")
    );
    assert!(undone[1].body.get("reply_markup").is_none());
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    // The same words are reviewed, and removed, again.
    let queued = review_jobs(&e).await?.len();
    e.handle(&message(5, MEMBER, ad), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), queued + 1);
    run_reviews(&e).await?;
    let blocks: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='ai_blocked' AND user_id=?",
    ))
    .bind(&e.tenant)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(blocks, 2);
    // A second tap: the mark is gone already, said in an alert.
    let again = e.handle(&click(6, ADMIN, &undo), AT).await?;
    assert_eq!(methods(&again), vec!["answerCallbackQuery"]);
    assert!(again[0].body["text"].as_str().unwrap().contains("已經取消"));

    // The card gone: a trial of freed words carries the same button. Two
    // freed texts in the tried one are both taken back by it.
    e.handle(&click(7, ADMIN, "ai:free:42"), AT).await?;
    e.handle(&message(8, 45, other), AT).await?;
    run_reviews(&e).await?;
    e.handle(&click(9, ADMIN, "ai:free:45"), AT).await?;
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 2));
    e.handle(&message(10, ADMIN, &format!("测 {both}")), AT)
        .await?;
    let reports = run_reviews(&e).await?;
    let report = reports
        .iter()
        .find(|x| {
            x.body["text"]
                .as_str()
                .is_some_and(|t| t.contains("不送審"))
        })
        .expect("the trial's report");
    let (label, undo) = button(report);
    assert!(label.contains("取消誤判"), "{label}");
    assert_eq!(undo.matches(',').count(), 1, "{undo}");
    assert!(undo.len() <= 64, "{undo}");
    let undone = e.handle(&click(11, ADMIN, &undo), AT).await?;
    assert!(
        undone[1].body["text"]
            .as_str()
            .unwrap()
            .contains("已取消誤判記錄")
    );
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    // Tried again, the models are asked.
    e.handle(&message(12, ADMIN, &format!("测 {ad}")), AT)
        .await?;
    let report = texts(&run_reviews(&e).await?);
    assert!(report.contains("75%"), "{report}");
    Ok(())
}

/// The owner 10-05: 「百分之95以上直接封」, a mute for good by the user's
/// choice. A model's score at the group's highest threshold: the message
/// goes, the mute carries no end, no sum is offered and one left by an
/// earlier mute goes too. Below it the mute has its end and its sum; and
/// what the memory knows, its 100 being no model's score, mutes that way too.
#[tokio::test]
async fn a_models_score_at_the_highest_threshold_mutes_for_good() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.96), ("cheap", 0.90)], &[]))).await?;
    // Never, unless the group sets it.
    assert_eq!(ai::Settings::default().forever_score, 101);
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            mute_score: 90,
            forever_score: 95,
            ..Default::default()
        },
    )
    .await?;
    muted(&e, MEMBER).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert!(effects[1].body.get("until_date").is_none());
    assert_eq!(effects[1].body["_automatic_moderation"]["forever"], true);
    // It passed its send-time checks and reached the platform without an end.
    let sent = mutes_sent(&api, MEMBER);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].get("until_date").is_none(), "{sent:?}");
    let card = effects[2].body["text"].as_str().unwrap();
    assert!(
        card.contains("96%")
            && card.contains("刪除訊息並永久禁言")
            && card.contains("不能自助解除"),
        "{card}"
    );
    let keyboard = effects[2].body["reply_markup"].to_string();
    assert!(
        keyboard.contains("ai:free:42") && !keyboard.contains("start=appeal"),
        "{keyboard}"
    );
    assert_eq!(appeals(&e, MEMBER).await?, 0);
    assert!(
        texts(&e.handle(&private(2, MEMBER, "/start appeal"), AT).await?)
            .contains("沒有可以自助解封")
    );
    // On the moderation log as a mute of no length: for good.
    let detail: String = sqlx::query_scalar(&e.db.sql(
        "SELECT detail FROM moderation_log WHERE tenant=? AND chat_id=? AND target=? AND action='mute'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    let detail: Value = serde_json::from_str(&detail)?;
    assert_eq!(
        (detail["seconds"].as_i64(), &detail["source"]),
        (Some(0), &json!("ai"))
    );

    // At the mute score, below the highest: an end, and the sum.
    e.handle(&message(3, 45, "cheap"), AT).await?;
    run_reviews(&e).await?;
    let sent = mutes_sent(&api, 45);
    assert!(
        sent[0]["until_date"].as_i64().is_some_and(|t| t > AT),
        "{sent:?}"
    );
    assert_eq!(appeals(&e, 45).await?, 1);

    // The memory's 100 is no model's score.
    let ad = "跑分代收 日入8000 私聊";
    memory::learn(&e.db, &e.tenant, ad, "", "admin", AT).await?;
    let struck = e.handle(&message(4, 46, ad), AT).await?;
    assert_eq!(
        methods(&struck),
        vec!["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert!(struck[1].body["until_date"].as_i64().is_some());
    let card = texts(&struck);
    assert!(
        card.contains("100%") && card.contains("刪除訊息並禁言") && !card.contains("永久"),
        "{card}"
    );
    assert_eq!(appeals(&e, 46).await?, 1);
    Ok(())
}

/// The user 10-06: 「95 以上直接封禁出群，不能再進」, as a choice beside the
/// mute for good. With it on, a model's score at the highest threshold
/// removes the message and bans: no mute, no sum; the card says so and
/// offers 「↩️ 誤判解封」 in place of the mute's buttons, which lifts the ban
/// and keeps the text as a mistake. Below that score the mute is as before,
/// and what the memory knows never bans.
#[tokio::test]
async fn a_models_score_at_the_highest_threshold_bans_when_the_group_says_so() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.96), ("cheap", 0.90)], &[]))).await?;
    // Off unless the group turns it on.
    assert!(!ai::Settings::default().forever_ban);
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            mute_score: 90,
            forever_score: 95,
            forever_ban: true,
            ..Default::default()
        },
    )
    .await?;
    muted(&e, MEMBER).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["deleteMessage", "banChatMember", "sendMessage"]
    );
    // A ban with no end, and it reached the platform; nothing was muted.
    assert!(effects[1].body.get("until_date").is_none());
    let bans = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, body)| method == "banChatMember" && body["user_id"] == MEMBER)
        .count();
    assert_eq!(bans, 1);
    assert!(mutes_sent(&api, MEMBER).is_empty());
    assert_eq!(
        modlog::from_effect(&effects[1]),
        Some(Entry::new(0, MEMBER, "ban", "ai"))
    );
    let card = effects[2].body["text"].as_str().unwrap();
    assert!(
        card.contains("96%") && card.contains("刪除訊息並封禁出群") && card.contains("不能再進群"),
        "{card}"
    );
    let keyboard = effects[2].body["reply_markup"].to_string();
    assert!(
        keyboard.contains("ai:ok:42")
            && keyboard.contains("ai:unban:42")
            && !keyboard.contains("ai:free:42")
            && !keyboard.contains("ai:ban:42")
            && !keyboard.contains("start=appeal"),
        "{keyboard}"
    );
    // The sum an earlier mute left is gone.
    assert_eq!(appeals(&e, MEMBER).await?, 0);

    // 「↩️ 誤判解封」: administrators only; the ban is lifted, on the log
    // under the administrator, and the card can take the mark back.
    let effects = e.handle(&click(2, 43, "ai:unban:42"), AT).await?;
    assert_eq!(methods(&effects), vec!["answerCallbackQuery"]);
    let effects = e.handle(&click(3, ADMIN, "ai:unban:42"), AT).await?;
    assert_eq!(
        methods(&effects),
        vec!["answerCallbackQuery", "editMessageText", "unbanChatMember"]
    );
    assert_eq!(effects[2].body["only_if_banned"], true);
    assert_eq!(
        modlog::from_effect(&effects[2]),
        Some(Entry::new(ADMIN, MEMBER, "unban", "ai"))
    );
    assert!(
        effects[1].body["text"]
            .as_str()
            .unwrap()
            .contains("已解除封禁"),
        "{}",
        effects[1].body["text"]
    );
    assert!(
        effects[1].body["reply_markup"]
            .to_string()
            .contains("ai:undo:"),
        "{}",
        effects[1].body["reply_markup"]
    );

    // At the mute score, below the highest: a mute with its end and its sum.
    e.handle(&message(4, 45, "cheap"), AT).await?;
    run_reviews(&e).await?;
    let sent = mutes_sent(&api, 45);
    assert!(
        sent.len() == 1 && sent[0]["until_date"].as_i64().is_some_and(|t| t > AT),
        "{sent:?}"
    );
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(method, body)| method == "banChatMember" && body["user_id"] == 45)
    );
    assert_eq!(appeals(&e, 45).await?, 1);
    Ok(())
}

/// The owner 10-05: 「超过自助解封时间永久封禁」, a mute for good by the
/// user's choice. With a deadline set, the card and the sum say how long is
/// left; when it comes and the member is still muted, the mute loses its end
/// and the sum is no longer offered.
#[tokio::test]
async fn past_its_deadline_the_sum_is_gone_and_the_mute_is_for_good() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    // No limit, unless the group sets one.
    assert_eq!(ai::Settings::default().appeal_deadline, 0);
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            appeal_deadline: 86400,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    let card = texts(&run_reviews(&e).await?);
    assert!(card.contains("24 小時內沒有解除，禁言將改為永久"), "{card}");
    let due: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT due_at FROM jobs WHERE tenant=? AND kind='ai_appeal_end'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(due, AT + 86400);
    let sum = texts(
        &e.handle(&private(2, MEMBER, "/start appeal"), AT + 3000)
            .await?,
    );
    assert!(
        sum.contains("自助解封還剩 23 小時 10 分鐘") && sum.contains("逾期禁言將改為永久"),
        "{sum}"
    );
    platform_mutes(&api, MEMBER);
    // Not before its time.
    assert_eq!(run_deadlines(&e, AT + 86399).await?, 0);
    assert_eq!(mutes_sent(&api, MEMBER).len(), 1);
    // The deadline, then the mute it queued.
    assert_eq!(run_deadlines(&e, AT + 86400).await?, 2);
    let sent = mutes_sent(&api, MEMBER);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].get("until_date").is_none(), "{sent:?}");
    assert_eq!(appeals(&e, MEMBER).await?, 0);
    assert!(
        texts(
            &e.handle(&private(3, MEMBER, "/start appeal"), AT + 86401)
                .await?
        )
        .contains("沒有可以自助解封")
    );
    let logged: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT detail FROM moderation_log WHERE tenant=? AND chat_id=? AND target=? AND action='mute' ORDER BY created_at,id",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(
        logged
            .iter()
            .any(|detail| serde_json::from_str::<Value>(detail).unwrap()["seconds"] == 0),
        "{logged:?}"
    );
    Ok(())
}

/// Run whatever is due at `at` (a review queued after AT, and what it queues).
async fn run_jobs_at(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        runtime::execute_job_at(e, &job, at).await?;
    }
    Ok(())
}

/// The deadline leaves alone whoever it no longer concerns: a member who
/// answered the sum, one an administrator freed, one whose mute ended or was
/// lifted in Telegram, and a later mute's appeal, which has its own deadline.
#[tokio::test]
async fn the_deadline_leaves_alone_whoever_it_no_longer_concerns() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            appeal_deadline: 3600,
            ..Default::default()
        },
    )
    .await?;
    // 42 answers the sum; an administrator frees 45; 46's mute was lifted in
    // Telegram (the platform no longer reports a mute); 47 stays muted.
    for (id, user) in [(1, MEMBER), (2, 45), (3, 46), (4, 47)] {
        e.handle(&message(id, user, "buy now"), AT).await?;
        run_reviews(&e).await?;
    }
    for user in [MEMBER, 45, 47, 49] {
        platform_mutes(&api, user);
    }
    e.handle(&private(5, MEMBER, "/start appeal"), AT).await?;
    let (answer, _, _) = open_sum(&e, MEMBER).await?;
    e.handle(&private(6, MEMBER, &answer.to_string()), AT)
        .await?;
    e.handle(&click(7, ADMIN, "ai:free:45"), AT).await?;
    // 49 is muted, freed by an administrator, and muted again ten seconds
    // later: two appeals, each with its own deadline. (Freed as mistaken,
    // the same words would no longer be reviewed: that record is put aside.)
    sqlx::query(&e.db.sql("DELETE FROM ad_memory_exempt WHERE tenant=?"))
        .bind(&e.tenant)
        .execute(&e.db.pool)
        .await?;
    e.handle(&message(8, 49, "buy now"), AT + 10).await?;
    run_jobs_at(&e, AT + 10).await?;
    e.handle(&click(9, ADMIN, "ai:free:49"), AT + 10).await?;
    sqlx::query(&e.db.sql("DELETE FROM ad_memory_exempt WHERE tenant=?"))
        .bind(&e.tenant)
        .execute(&e.db.pool)
        .await?;
    e.handle(&message(10, 49, "buy now"), AT + 20).await?;
    run_jobs_at(&e, AT + 20).await?;
    assert_eq!(appeals(&e, 49).await?, 1);

    let sent = |api: &Api| -> Vec<usize> {
        [MEMBER, 45, 46, 47, 49]
            .iter()
            .map(|user| mutes_sent(api, *user).len())
            .collect()
    };
    let before = sent(&api);
    // Four deadlines, and one mute for good: 47's.
    assert_eq!(run_deadlines(&e, AT + 3600).await?, 5);
    assert_eq!(
        sent(&api),
        vec![before[0], before[1], before[2], before[3] + 1, before[4]]
    );
    // 46's appeal is over all the same: there is no mute left to lift.
    assert_eq!(appeals(&e, 46).await?, 0);
    // 49's first deadline passes the later appeal by; the second is its own.
    assert_eq!(run_deadlines(&e, AT + 3610).await?, 1);
    assert_eq!(
        (mutes_sent(&api, 49).len(), appeals(&e, 49).await?),
        (before[4], 1)
    );
    assert_eq!(run_deadlines(&e, AT + 3620).await?, 2);
    assert_eq!(
        (mutes_sent(&api, 49).len(), appeals(&e, 49).await?),
        (before[4] + 1, 0)
    );
    Ok(())
}

/// A group that switched the deadline off since: the mute stays as it was
/// set and the sum stays open.
#[tokio::test]
async fn a_deadline_switched_off_since_ends_nothing() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    let with_deadline = ai::Settings {
        enabled: true,
        appeal_deadline: 3600,
        ..Default::default()
    };
    e.db.put_settings(&e.scope(CHAT), "ai", &with_deadline)
        .await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    platform_mutes(&api, MEMBER);
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            appeal_deadline: 0,
            ..with_deadline
        },
    )
    .await?;
    assert_eq!(run_deadlines(&e, AT + 3600).await?, 1);
    assert_eq!(
        (mutes_sent(&api, MEMBER).len(), appeals(&e, MEMBER).await?),
        (1, 1)
    );
    // The sum is still offered.
    assert!(
        texts(
            &e.handle(&private(2, MEMBER, "/start appeal"), AT + 3601)
                .await?
        )
        .contains(" = ?")
    );
    Ok(())
}

/// The three settings are on the page (有頭銜不審核 on from the start, the
/// other two off until set), and kept in order:
/// the score that mutes for good is never below the mute score, and the
/// deadline is a minute to thirty days, typed with days too.
#[tokio::test]
async fn the_new_settings_are_set_from_the_page_and_kept_in_order() -> Result<()> {
    let (e, api) = setup(None).await?;
    let open = |id: i64| private_click(id, OWNER, &format!("m:{CHAT}:ai"));
    let page = e.handle(&open(1), AT).await?;
    let buttons = screen_of(&page);
    for data in [
        format!("p:{CHAT}:ai:mute_score:90"),
        format!("p:{CHAT}:ai:forever_score:95"),
        format!("p:{CHAT}:ai:forever_score:101"),
        format!("f:{CHAT}:ai:forever_score"),
        format!("p:{CHAT}:ai:appeal_deadline:86400"),
        format!("p:{CHAT}:ai:appeal_deadline:0"),
        format!("f:{CHAT}:ai:appeal_deadline"),
        format!("f:{CHAT}:ai:skip_titled"),
        format!("f:{CHAT}:ai:forever_ban"),
    ] {
        assert!(
            buttons.contains(&format!("\"{data}\"")),
            "{data}: {buttons}"
        );
    }
    let text = drawn(&page, &api);
    assert!(
        text.contains("永久禁言門檻: 不啟用")
            && text.contains("有頭銜不審核: ✅ 開啟")
            && text.contains("期限不限"),
        "{text}"
    );
    for (id, data) in [
        (2, format!("p:{CHAT}:ai:mute_score:90")),
        (3, format!("p:{CHAT}:ai:forever_score:95")),
        (4, format!("p:{CHAT}:ai:appeal_deadline:86400")),
        (5, format!("f:{CHAT}:ai:skip_titled")),
    ] {
        e.handle(&private_click(id, OWNER, &data), AT).await?;
    }
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(
        (
            settings.mute_score,
            settings.forever_score,
            settings.appeal_deadline,
            settings.skip_titled
        ),
        (90, 95, 86400, false)
    );
    let text = drawn(&e.handle(&open(6), AT).await?, &api);
    assert!(
        text.contains("永久禁言門檻: 95 分")
            && text.contains("有頭銜不審核: ❌ 關閉")
            && text.contains("期限 24 小時（逾期改為永久禁言）"),
        "{text}"
    );
    // The mute score cannot pass the score that mutes for good, nor that
    // one go below it; 不禁言 leaves it free.
    e.handle(
        &private_click(7, OWNER, &format!("f:{CHAT}:ai:forever_score")),
        AT,
    )
    .await?;
    assert!(e.handle(&private(8, OWNER, "80"), AT).await.is_err());
    e.handle(
        &private_click(9, OWNER, &format!("p:{CHAT}:ai:mute_score:101")),
        AT,
    )
    .await?;
    e.handle(
        &private_click(10, OWNER, &format!("f:{CHAT}:ai:forever_score")),
        AT,
    )
    .await?;
    e.handle(&private(11, OWNER, "80"), AT).await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!((settings.mute_score, settings.forever_score), (101, 80));
    // 10-06: the highest score bans instead, once ticked; the page says so.
    assert!(!settings.forever_ban);
    e.handle(
        &private_click(40, OWNER, &format!("f:{CHAT}:ai:forever_ban")),
        AT,
    )
    .await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(settings.forever_ban);
    let text = drawn(&e.handle(&open(41), AT).await?, &api);
    assert!(text.contains("改為封禁出群（不能再進群）"), "{text}");
    assert!(
        ai::Settings {
            mute_score: 90,
            forever_score: 80,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        ai::Settings {
            delete_score: 65,
            mute_score: 101,
            forever_score: 60,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    // The deadline typed: days too; under a minute or past thirty days not.
    for (id, typed, kept) in [
        (12, "2天", 172_800),
        (14, "1小時30分", 5400),
        (16, "30", 5400),
        (18, "31天", 5400),
        (20, "0", 0),
    ] {
        e.handle(
            &private_click(id, OWNER, &format!("f:{CHAT}:ai:appeal_deadline")),
            AT,
        )
        .await?;
        let typed = e.handle(&private(id + 1, OWNER, typed), AT).await;
        let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
        assert_eq!(settings.appeal_deadline, kept, "{typed:?}");
    }
    Ok(())
}

/// 10-06, the live bot: 「测 ㄒㄑ歡迎」 typed at the test word's prompt, meant
/// as a trial, became the group's word, and 「测」 in reply answered nothing
/// from then on. A word with a blank in it is refused and says where a trial
/// goes; a group already holding one still changes its other settings, and
/// takes a proper word again.
#[tokio::test]
async fn the_test_word_takes_no_blank() -> Result<()> {
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    async fn word(e: &Engine) -> Result<String> {
        let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
        Ok(settings.test_word)
    }
    let trial = |id: i64| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"Admin"},
            "text":"測","reply_to_message":{"message_id":7,"date":AT-1,
                "chat":{"id":CHAT,"type":"supergroup"},
                "from":{"id":MEMBER,"first_name":"Mem"},"text":"buy now"}}}))
        .unwrap()
    };
    e.handle(
        &private_click(1, OWNER, &format!("f:{CHAT}:ai:test_word")),
        AT,
    )
    .await?;
    let refused = e.handle(&private(2, OWNER, "测 ㄒㄑ歡迎"), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("測試關鍵字不能有空白")),
        "{refused:?}"
    );
    assert_eq!(word(&e).await?, "测");
    // The word still answers.
    assert!(e.handle(&trial(3), AT).await?.is_empty());
    // (An ad tried in reply is answered by the ban's card since 10-13.)
    assert!(texts(&run_reviews(&e).await?).contains("95%"));
    assert_eq!(review_jobs(&e).await?.len(), 1);
    // One word is taken, as before.
    e.handle(
        &private_click(4, OWNER, &format!("f:{CHAT}:ai:test_word")),
        AT,
    )
    .await?;
    e.handle(&private(5, OWNER, "试"), AT).await?;
    assert_eq!(word(&e).await?, "试");

    // A group that holds such a word from before: 「测」 answers nothing
    // there (what the group saw), its other settings still save, and a
    // proper word sets it right.
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            test_word: "测 ㄒㄑ歡迎".into(),
            ..Default::default()
        },
    )
    .await?;
    let jobs = review_jobs(&e).await?.len();
    e.handle(&trial(6), AT).await?;
    assert_eq!(review_jobs(&e).await?.len(), jobs);
    e.handle(
        &private_click(7, OWNER, &format!("f:{CHAT}:ai:appeal_rounds")),
        AT,
    )
    .await?;
    e.handle(&private(8, OWNER, "7"), AT).await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert_eq!(
        (settings.appeal_rounds, settings.test_word.as_str()),
        (7, "测 ㄒㄑ歡迎")
    );
    e.handle(
        &private_click(9, OWNER, &format!("f:{CHAT}:ai:test_word")),
        AT,
    )
    .await?;
    e.handle(&private(10, OWNER, "测"), AT).await?;
    assert_eq!(word(&e).await?, "测");
    assert!(e.handle(&trial(11), AT).await?.is_empty());
    assert_eq!(review_jobs(&e).await?.len(), jobs + 1);
    Ok(())
}

// ---- 10-09: a card an administrator settled goes five seconds later ---------

/// A tap by `from` on the card as the platform numbered it (`Api` gives
/// every message it sends 50).
fn card_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"Admin"},"data":data,
        "message":{"message_id":50,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":99,"is_bot":true},"text":"🚫 AI 攔截廣告"}}})).unwrap()
}
/// Queue what handling update `update` gave, as the runtime does once an
/// update is handled, and run whatever is due at `at`.
async fn deliver(e: &Engine, update: i64, effects: &[Effect], at: i64) -> Result<()> {
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &format!("{}:update:{update}", e.tenant),
        &e.tenant,
        effects,
        at,
    )
    .await?;
    tx.commit().await?;
    run_jobs_at(e, at).await
}
/// The card's removal as queued: when it is due and how it stands.
async fn card_removals(e: &Engine) -> Result<Vec<(i64, String)>> {
    let rows: Vec<(String, i64, String)> = sqlx::query_as(&e.db.sql(
        "SELECT body,due_at,state FROM jobs WHERE tenant=? AND body LIKE '%deleteMessages%' ORDER BY due_at",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let mut removals = vec![];
    for (body, due, state) in rows {
        let job: Effect = serde_json::from_str(&body)?;
        if job.body["chat_id"] == CHAT && job.body["message_ids"] == json!([50]) {
            removals.push((due, state));
        }
    }
    Ok(removals)
}
/// Whether the platform was asked to remove the card.
fn card_removed(api: &Api) -> bool {
    api.calls.lock().unwrap().iter().any(|(method, body)| {
        method == "deleteMessages" && body["chat_id"] == CHAT && body["message_ids"] == json!([50])
    })
}

/// The user 10-09, on a card an administrator had banned from: once an
/// administrator has acted on the verdict, 「被紅色圈起來的系統訊息，要在…5
/// 秒後自動刪除」, with no switch. The card, the administrator's line on it,
/// goes five seconds after that line lands, ahead of the time the group keeps
/// for it; what the button does is sent as before.
#[tokio::test]
async fn a_settled_card_goes_five_seconds_after_the_button() -> Result<()> {
    let (e, api) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    // Posted, the card has the group's own time: sixty seconds.
    assert_eq!(card_removals(&e).await?, vec![(AT + 60, "pending".into())]);

    // 「🚫 封禁出群」 ten seconds in: the line lands and the ban is sent.
    let pressed = e
        .handle(&card_click(2, ADMIN, "ai:ban:42"), AT + 10)
        .await?;
    deliver(&e, 2, &pressed, AT + 10).await?;
    let sent = api.calls.lock().unwrap().clone();
    let line = sent
        .iter()
        .find(|(method, body)| method == "editMessageText" && body["message_id"] == 50)
        .map(|(_, body)| body.clone())
        .expect("the administrator's line on the card");
    assert!(
        line["text"]
            .as_str()
            .is_some_and(|text| text.contains("已封禁出群")),
        "{line}"
    );
    // Nothing of the bot's own went to the platform with it.
    assert!(
        line.as_object()
            .is_some_and(|sent| sent.keys().all(|key| !key.starts_with('_'))),
        "{line}"
    );
    assert!(
        sent.iter()
            .any(|(method, body)| method == "banChatMember" && body["user_id"] == MEMBER),
        "{sent:?}"
    );
    // The card goes five seconds after the line, not at its sixty.
    assert_eq!(card_removals(&e).await?, vec![(AT + 15, "pending".into())]);
    run_jobs_at(&e, AT + 14).await?;
    assert!(!card_removed(&api), "before its time");
    run_jobs_at(&e, AT + 15).await?;
    assert!(card_removed(&api));
    assert_eq!(card_removals(&e).await?, vec![(AT + 15, "done".into())]);
    Ok(())
}

/// A card the group keeps (審判卡片幾秒後刪除: 0) goes five seconds after it
/// is settled all the same; a card whose own time comes sooner keeps that
/// time.
#[tokio::test]
async fn a_settled_card_goes_whatever_time_the_group_keeps() -> Result<()> {
    // Kept: nothing waits for the card until a button settles it.
    let (e, api) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            card_seconds: 0,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    assert!(card_removals(&e).await?.is_empty());
    let pressed = e
        .handle(&card_click(2, ADMIN, "ai:ok:42"), AT + 600)
        .await?;
    deliver(&e, 2, &pressed, AT + 600).await?;
    assert_eq!(card_removals(&e).await?, vec![(AT + 605, "pending".into())]);
    run_jobs_at(&e, AT + 605).await?;
    assert!(card_removed(&api));

    // Its own sixty seconds two seconds away: not put off to sixty-three.
    let (e, _) = setup(Some(fake(&[("buy now", 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, "buy now"), AT).await?;
    run_reviews(&e).await?;
    let pressed = e
        .handle(&card_click(2, ADMIN, "ai:free:42"), AT + 58)
        .await?;
    deliver(&e, 2, &pressed, AT + 58).await?;
    assert_eq!(card_removals(&e).await?, vec![(AT + 60, "pending".into())]);
    Ok(())
}

/// Asked which buttons settle a card, the user: 「三種都算」. 「✅ 判定正確」,
/// 「↩️ 誤判解禁」 and 「↩️ 誤判解封」 time the card as 「🚫 封禁出群」 does. A
/// member's refused tap times nothing; neither does 「↪️ 取消誤判」, which a
/// trial's report carries too.
#[tokio::test]
async fn every_button_that_settles_a_card_times_it() -> Result<()> {
    let ad = "国庆快乐呀 全场8折优惠送福利~ 老客户专享 本周末截止 欢迎咨询";
    let (e, _) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    e.handle(&message(1, MEMBER, ad), AT).await?;
    run_reviews(&e).await?;
    let refused = e.handle(&click(2, 43, "ai:ban:42"), AT).await?;
    assert_eq!(methods(&refused), vec!["answerCallbackQuery"]);
    assert!(refused[0].body.get("_after_send").is_none());
    let timed = |effects: &[Effect]| -> Value {
        assert_eq!(effects[1].method, "editMessageText", "{effects:?}");
        effects[1].body["_after_send"]["delete_after"].clone()
    };
    let confirmed = e.handle(&click(3, ADMIN, "ai:ok:42"), AT).await?;
    assert_eq!(timed(&confirmed), 5);
    // 「↩️ 誤判解禁」: timed, and still carrying the way back.
    let freed = e.handle(&click(4, ADMIN, "ai:free:42"), AT).await?;
    assert_eq!(timed(&freed), 5);
    let undo = freed[1].body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .expect("the way back")
        .to_owned();
    assert!(undo.starts_with("ai:undo:"), "{undo}");
    let undone = e.handle(&click(5, ADMIN, &undo), AT).await?;
    assert_eq!(
        methods(&undone),
        vec!["answerCallbackQuery", "editMessageText"]
    );
    assert!(undone[1].body.get("_after_send").is_none(), "{undone:?}");
    for (id, data) in [(6, "ai:ban:42"), (7, "ai:unban:42")] {
        let effects = e.handle(&click(id, ADMIN, data), AT).await?;
        assert_eq!(timed(&effects), 5, "{data}");
    }
    Ok(())
}

// ---- 10-13 (1.1 補四十): 「测」 in reply acts when the AI finds an ad too -----

/// `from`'s `word`, in reply to the message `replied`.
fn trying(id: i64, from: i64, word: &str, replied: &Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Admin"},
        "text":word,"reply_to_message":replied}}))
    .unwrap()
}
/// A message of `from`'s, as a reply to it carries it.
fn posted(id: i64, from: i64, text: &str, date: i64) -> Value {
    json!({"message_id":id,"date":date,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":from,"first_name":"Spam<mer"},"text":text})
}
/// What the platform was asked by `method`.
fn asked(api: &Api, method: &str) -> Vec<Value> {
    api.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(called, _)| called == method)
        .map(|(_, body)| body.clone())
        .collect()
}
/// A tap by `from` on a trial's report as the platform numbered it (`Api`
/// gives every message it sends 50).
fn report_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"Admin"},"data":data,
        "message":{"message_id":50,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":99,"is_bot":true},"text":"🧪 AI 審核測試"}}})).unwrap()
}
/// The one button under `effect`: its label and its data.
fn only_button(effect: &Effect) -> (String, String) {
    let keyboard = effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .expect("a keyboard");
    assert_eq!(keyboard.len(), 1, "{keyboard:?}");
    assert_eq!(
        keyboard[0].as_array().map(Vec::len),
        Some(1),
        "{keyboard:?}"
    );
    (
        keyboard[0][0]["text"].as_str().unwrap().to_owned(),
        keyboard[0][0]["callback_data"].as_str().unwrap().to_owned(),
    )
}
/// The blocks noted for `user`.
async fn blocks(e: &Engine, user: i64) -> Result<Vec<Value>> {
    let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND chat_id=? AND user_id=? AND action='ai_blocked'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(bodies
        .iter()
        .map(|body| serde_json::from_str(body))
        .collect::<Result<_, _>>()?)
}

/// The user 10-13, of ads the review let by: 「出現AI檢測失敗的廣告 管理員（白
/// 名單）回覆 測…自動判別威脅程度（計分學習）+封鎖踢出」; asked what when the
/// AI finds none, 「AI 同意才處置」; how, 「直接封禁出群」; and whether groups
/// choose, 「各群開關，預設開」. An operator's 「測」 alone in reply to an ad
/// the AI finds too: the member is banned under the operator's name, every
/// message of theirs the bot saw goes with the one tried, the memory keeps the
/// ad, and the card, an answer to the 「測」, stays as long as the group keeps
/// its cards and takes it back with 「↩️ 誤判解封」.
#[tokio::test]
async fn a_trial_in_reply_bans_when_the_ai_finds_an_ad_too() -> Result<()> {
    let ad = "buy now";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    // On unless the group turns it off.
    assert!(ai::Settings::default().test_acts);
    // What the member said before, which the bot saw.
    e.handle(&message(21, MEMBER, "hello there"), AT).await?;
    assert!(
        e.handle(
            &trying(31, ADMIN, "測", &posted(27, MEMBER, ad, AT - 1)),
            AT
        )
        .await?
        .is_empty()
    );
    let effects = run_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["banChatMember", "sendMessage", "deleteMessages"]
    );
    // The ban is the operator's, with no end, checked live when sent; it
    // reached the platform, and nobody was muted.
    assert_eq!(effects[0].body["user_id"], MEMBER);
    assert!(effects[0].body.get("until_date").is_none());
    assert_eq!(effects[0].body["_manual_moderation"]["actor"], ADMIN);
    assert_eq!(
        modlog::from_effect(&effects[0]),
        Some(Entry::new(ADMIN, MEMBER, "ban", "ai"))
    );
    let bans = asked(&api, "banChatMember");
    assert!(bans.len() == 1 && bans[0]["user_id"] == MEMBER, "{bans:?}");
    assert!(mutes_sent(&api, MEMBER).is_empty());
    // Every message of theirs the bot saw, and the one tried.
    assert_eq!(effects[2].body["message_ids"], json!([21, 27]));
    assert!(
        asked(&api, "deleteMessages")
            .iter()
            .any(|body| body["message_ids"] == json!([21, 27]))
    );
    // The card: the score, what was done, who asked, what was learned, and
    // the way back; an answer to the 「測」, kept the group's sixty seconds.
    let card = &effects[1].body;
    let text = card["text"].as_str().unwrap();
    assert!(
        text.contains("AI 攔截廣告")
            && text.contains("95%")
            && text.contains("刪除對方近 48 小時的訊息並封禁出群")
            && text.contains("觸發")
            && text.contains("tg://user?id=2\"")
            && text.contains("的測試")
            && text.contains("Spam&lt;mer")
            && text.contains("學習")
            && text.contains("誤判解封"),
        "{text}"
    );
    assert_eq!(card["reply_parameters"]["message_id"], 31);
    assert_eq!(card["_after_send"]["delete_after"], 60);
    let keyboard = card["reply_markup"].to_string();
    assert!(
        keyboard.contains("ai:ok:42")
            && keyboard.contains("ai:unban:42")
            && !keyboard.contains("ai:free:42")
            && !keyboard.contains("ai:ban:42")
            && !keyboard.contains("ai:mark")
            && !keyboard.contains("start=appeal"),
        "{keyboard}"
    );
    // The memory keeps the ad; the block is noted with the operator.
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));
    let noted = blocks(&e, MEMBER).await?;
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert_eq!(
        (
            &noted[0]["trial"],
            &noted[0]["ban"],
            &noted[0]["message"],
            &noted[0]["overruled"],
            &noted[0]["score"],
            &noted[0]["text"]
        ),
        (
            &json!(ADMIN),
            &json!(true),
            &json!(27),
            &json!(false),
            &json!(95),
            &json!(ad)
        )
    );
    // On the moderation log as the operator's, once sent.
    let logged: Vec<(i64, i64, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT actor,target,action FROM moderation_log WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(logged, vec![(ADMIN, MEMBER, "ban".to_owned())]);
    // The next newcomer's copy goes at once, by the memory.
    let struck = e.handle(&message(41, 45, ad), AT).await?;
    assert!(texts(&struck).contains("本地記憶庫攔截"));

    // 「↩️ 誤判解封」: operators only; the ban is lifted under the operator's
    // name and the words kept as a mistake, with the way back from that.
    let refused = e.handle(&click(51, 43, "ai:unban:42"), AT).await?;
    assert_eq!(methods(&refused), vec!["answerCallbackQuery"]);
    let lifted = e.handle(&click(52, ADMIN, "ai:unban:42"), AT).await?;
    assert_eq!(
        methods(&lifted),
        vec!["answerCallbackQuery", "editMessageText", "unbanChatMember"]
    );
    assert_eq!(
        modlog::from_effect(&lifted[2]),
        Some(Entry::new(ADMIN, MEMBER, "unban", "ai"))
    );
    assert!(
        lifted[1].body["text"]
            .as_str()
            .unwrap()
            .contains("已解除封禁"),
        "{}",
        lifted[1].body["text"]
    );
    assert!(only_button(&lifted[1]).1.starts_with("ai:undo:"));
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));
    Ok(())
}

/// 「AI 同意才處置」: a verdict of no ad does nothing to the member. The
/// report says so and carries 「🚫 這是廣告」 for whoever operates the bot to
/// say it is one anyway: then the ban, the messages and the memory are as the
/// AI's own yes has them, under the name of whoever tapped; the report says
/// who, becomes the way back and is timed from there. A second tap, a record
/// that is gone and a group that has turned the switch off since only say so.
#[tokio::test]
async fn a_trial_that_finds_no_ad_leaves_it_to_the_operator() -> Result<()> {
    let words = "nice day today my friends";
    let (e, api) = setup(Some(fake(&[(words, 0.1)], &[]))).await?;
    e.handle(
        &trying(31, ADMIN, "测", &posted(27, MEMBER, words, AT - 1)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(methods(&effects), vec!["sendMessage"]);
    let report = effects[0].body["text"].as_str().unwrap();
    assert!(
        report.contains("AI 審核測試")
            && report.contains("正常")
            && report.contains("10%")
            && report.contains("AI 沒有判成廣告，未處置"),
        "{report}"
    );
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 31);
    let (label, data) = only_button(&effects[0]);
    assert!(label.contains("這是廣告"), "{label}");
    assert_eq!(data, "ai:mark:42:31");
    // As a report was before: not timed. Nothing done, nothing learned.
    assert!(effects[0].body.get("_after_send").is_none());
    assert!(asked(&api, "banChatMember").is_empty());
    assert!(asked(&api, "deleteMessages").is_empty());
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    assert!(blocks(&e, MEMBER).await?.is_empty());

    // A member's tap is refused.
    let refused = e.handle(&report_click(32, 43, &data), AT).await?;
    assert_eq!(methods(&refused), vec!["answerCallbackQuery"]);
    assert_eq!(refused[0].body["show_alert"], true);
    assert!(blocks(&e, MEMBER).await?.is_empty());

    // The operator's: the ban first, then the report's new words, then the
    // deletion.
    let pressed = e.handle(&report_click(33, ADMIN, &data), AT).await?;
    assert_eq!(
        methods(&pressed),
        vec![
            "answerCallbackQuery",
            "banChatMember",
            "editMessageText",
            "deleteMessages"
        ]
    );
    assert_eq!(
        modlog::from_effect(&pressed[1]),
        Some(Entry::new(ADMIN, MEMBER, "ban", "ai"))
    );
    let edited = &pressed[2].body;
    let text = edited["text"].as_str().unwrap();
    assert!(
        text.contains("AI 審核測試")
            && text.contains("認定這是廣告")
            && text.contains("tg://user?id=2\"")
            && text.contains("已刪除對方近 48 小時的訊息並封禁出群")
            && text.contains("已記進本地記憶庫")
            && text.contains("誤判解封")
            && text.contains("60 秒後自動刪除"),
        "{text}"
    );
    assert_eq!(edited["message_id"], 50);
    assert_eq!(edited["_after_send"]["delete_after"], 60);
    let (label, undo) = only_button(&pressed[2]);
    assert!(label.contains("誤判解封"), "{label}");
    assert_eq!(undo, "ai:unban:42");
    assert_eq!(pressed[3].body["message_ids"], json!([27]));
    deliver(&e, 33, &pressed, AT).await?;
    let bans = asked(&api, "banChatMember");
    assert!(bans.len() == 1 && bans[0]["user_id"] == MEMBER, "{bans:?}");
    assert!(
        asked(&api, "deleteMessages")
            .iter()
            .any(|body| body["message_ids"] == json!([27]))
    );
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (1, 0));
    let noted = blocks(&e, MEMBER).await?;
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert_eq!(
        (
            &noted[0]["trial"],
            &noted[0]["overruled"],
            &noted[0]["stage"],
            &noted[0]["score"],
            &noted[0]["message"]
        ),
        (
            &json!(ADMIN),
            &json!(true),
            &json!("operator"),
            &Value::Null,
            &json!(27)
        )
    );

    // A second tap only says so.
    let again = e.handle(&report_click(34, ADMIN, &data), AT).await?;
    assert_eq!(methods(&again), vec!["answerCallbackQuery"]);
    assert!(
        again[0].body["text"]
            .as_str()
            .unwrap()
            .contains("已經處置過了"),
        "{:?}",
        again[0].body
    );
    assert_eq!(blocks(&e, MEMBER).await?.len(), 1);

    // 「↩️ 誤判解封」 takes it back: unbanned, out of the memory, a mistake.
    let lifted = e.handle(&report_click(35, ADMIN, &undo), AT).await?;
    assert_eq!(
        methods(&lifted),
        vec!["answerCallbackQuery", "editMessageText", "unbanChatMember"]
    );
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));

    // A trial whose record is gone, and a button that names none.
    let gone = e
        .handle(&report_click(36, ADMIN, "ai:mark:45:999"), AT)
        .await?;
    assert_eq!(methods(&gone), vec!["answerCallbackQuery"]);
    assert!(
        gone[0].body["text"]
            .as_str()
            .unwrap()
            .contains("只保留一天"),
        "{:?}",
        gone[0].body
    );
    assert!(
        e.handle(&report_click(37, ADMIN, "ai:mark:45"), AT)
            .await
            .is_err()
    );
    // The button of an ordinary review's job does not act either.
    e.handle(&message(61, 46, "hello there"), AT).await?;
    run_reviews(&e).await?;
    let plain = e
        .handle(&report_click(62, ADMIN, "ai:mark:46:61"), AT)
        .await?;
    assert_eq!(methods(&plain), vec!["answerCallbackQuery"]);
    assert!(blocks(&e, 46).await?.is_empty());

    // The group turns the switch off: a report's button from before says so.
    let other = "see you all tomorrow then";
    e.handle(&trying(71, ADMIN, "测", &posted(67, 47, other, AT - 1)), AT)
        .await?;
    let effects = run_reviews(&e).await?;
    let report = effects
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 71)
        .expect("the trial's report");
    let (_, data) = only_button(report);
    assert_eq!(data, "ai:mark:47:71");
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            test_acts: false,
            ..Default::default()
        },
    )
    .await?;
    let off = e.handle(&report_click(72, ADMIN, &data), AT).await?;
    assert_eq!(methods(&off), vec!["answerCallbackQuery"]);
    assert!(
        off[0].body["text"].as_str().unwrap().contains("已經關閉"),
        "{:?}",
        off[0].body
    );
    assert!(blocks(&e, 47).await?.is_empty());
    // So does one in a group whose AI review is off since.
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: false,
            ..Default::default()
        },
    )
    .await?;
    let off = e.handle(&report_click(73, ADMIN, &data), AT).await?;
    assert_eq!(methods(&off), vec!["answerCallbackQuery"]);
    assert!(
        off[0].body["text"].as_str().unwrap().contains("已經關閉"),
        "{:?}",
        off[0].body
    );
    assert!(blocks(&e, 47).await?.is_empty());
    assert_eq!(asked(&api, "banChatMember").len(), 1);
    Ok(())
}

/// Whom a trial does not act on, whatever the AI finds: the group's
/// administrators, the operator's own message, a channel identity, an
/// anonymous administrator; and nobody while the bot may not ban. The report
/// says why, and nothing is banned, deleted or learned.
#[tokio::test]
async fn a_trial_acts_on_members_only_and_says_why_not() -> Result<()> {
    let ad = "buy now";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    api.members.lock().unwrap().insert(
        77,
        json!({"status":"administrator","can_restrict_members":true,"user":{"id":77}}),
    );
    let mut channel = posted(27, 136817688, ad, AT - 1);
    channel["sender_chat"] = json!({"id":-1002222,"type":"channel","title":"Ads"});
    let mut anonymous = posted(28, 1087968824, ad, AT - 1);
    anonymous["sender_chat"] = json!({"id":CHAT,"type":"supergroup","title":"Test group"});
    for (id, replied, why) in [
        (31, posted(24, 77, ad, AT - 1), "不能對群組管理員執行此操作"),
        (
            32,
            posted(25, ADMIN, ad, AT - 1),
            "不能對自己或本機器人執行此操作",
        ),
        (
            33,
            posted(26, 99, ad, AT - 1),
            "不能對自己或本機器人執行此操作",
        ),
        (34, channel, "頻道身分"),
        (35, anonymous, "匿名管理員"),
    ] {
        e.handle(&trying(id, ADMIN, "测", &replied), AT).await?;
        let effects = run_reviews(&e).await?;
        let report = effects
            .iter()
            .find(|effect| effect.body["reply_parameters"]["message_id"] == id)
            .unwrap_or_else(|| panic!("no report for {id}: {effects:?}"));
        let text = report.body["text"].as_str().unwrap();
        assert!(
            text.contains("AI 審核測試")
                && text.contains("95%")
                && text.contains("未處置")
                && text.contains(why),
            "{id}: {text}"
        );
        assert!(report.body.get("reply_markup").is_none(), "{id}");
    }
    // The bot may not ban here: the member is left alone too.
    api.members.lock().unwrap().insert(
        99,
        json!({"status":"administrator","can_restrict_members":false,"can_delete_messages":true,"user":{"id":99}}),
    );
    e.handle(
        &trying(36, ADMIN, "测", &posted(29, MEMBER, ad, AT - 1)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    let report = effects
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 36)
        .expect("the trial's report");
    let text = report.body["text"].as_str().unwrap();
    assert!(
        text.contains("未處置") && text.contains("機器人在目標群組或頻道缺少執行權限"),
        "{text}"
    );
    assert!(asked(&api, "banChatMember").is_empty());
    assert!(asked(&api, "deleteMessages").is_empty());
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    for user in [77, ADMIN, 99, MEMBER] {
        assert!(blocks(&e, user).await?.is_empty(), "{user}");
    }
    Ok(())
}

/// A trial is the operator's own act, not the review's: it is not held to the
/// five minutes an automatic action has from the message, and says what it
/// could not delete. An hour-old ad goes with the ban; one older than a bot
/// may delete is left for a hand, the member's later messages still going;
/// and where the bot may not delete, the ban alone is sent.
#[tokio::test]
async fn a_trial_acts_on_an_old_message_and_says_what_it_cannot_delete() -> Result<()> {
    let ad = "buy now";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    // An hour old.
    e.handle(
        &trying(31, ADMIN, "测", &posted(27, MEMBER, ad, AT - 3600)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["banChatMember", "sendMessage", "deleteMessages"]
    );
    assert_eq!(effects[2].body["message_ids"], json!([27]));
    assert!(
        asked(&api, "banChatMember")
            .iter()
            .any(|body| body["user_id"] == MEMBER)
    );

    // Three days old: the ban, and what the member said since; the card says
    // the one tried is left.
    e.handle(&message(41, 45, "hello there"), AT).await?;
    e.handle(
        &trying(51, ADMIN, "测", &posted(47, 45, ad, AT - 3 * 86400)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    let mine: Vec<&Effect> = effects
        .iter()
        .filter(|effect| {
            effect.body["user_id"] == 45
                || effect.body["reply_parameters"]["message_id"] == 51
                || effect.body["message_ids"] == json!([41])
        })
        .collect();
    assert_eq!(
        mine.iter()
            .map(|effect| effect.method.as_str())
            .collect::<Vec<_>>(),
        vec!["banChatMember", "sendMessage", "deleteMessages"],
        "{effects:?}"
    );
    let text = mine[1].body["text"].as_str().unwrap();
    assert!(
        text.contains("被測的這則超過 48 小時") && text.contains("請手動刪除"),
        "{text}"
    );
    assert!(!asked(&api, "deleteMessages").iter().any(|body| {
        body["message_ids"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(47)))
    }));

    // The bot may ban and not delete: the ban, and the card says so.
    api.members.lock().unwrap().insert(
        99,
        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":false,"user":{"id":99}}),
    );
    e.handle(&trying(71, ADMIN, "测", &posted(67, 46, ad, AT - 1)), AT)
        .await?;
    let effects = run_reviews(&e).await?;
    let mine: Vec<&Effect> = effects
        .iter()
        .filter(|effect| {
            effect.body["user_id"] == 46 || effect.body["reply_parameters"]["message_id"] == 71
        })
        .collect();
    assert_eq!(
        mine.iter()
            .map(|effect| effect.method.as_str())
            .collect::<Vec<_>>(),
        vec!["banChatMember", "sendMessage"],
        "{effects:?}"
    );
    let text = mine[1].body["text"].as_str().unwrap();
    assert!(text.contains("機器人沒有刪除訊息的權限"), "{text}");
    assert!(!asked(&api, "deleteMessages").iter().any(|body| {
        body["message_ids"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(67)))
    }));
    Ok(())
}

/// One ban for one message: an operator who sends 「测」 twice at the same ad
/// gets the card once, and the second answer only says it was done. And what
/// an administrator freed as a mistake is not acted on: the trial says it is
/// not reviewed, as before.
#[tokio::test]
async fn a_second_trial_of_the_same_message_only_says_so() -> Result<()> {
    let ad = "buy now";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    let replied = posted(27, MEMBER, ad, AT - 1);
    e.handle(&trying(31, ADMIN, "测", &replied), AT).await?;
    e.handle(&trying(32, ADMIN, "测", &replied), AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(asked(&api, "banChatMember").len(), 1);
    assert_eq!(blocks(&e, MEMBER).await?.len(), 1);
    // Whichever ran first got the card; the other only says it was done.
    let answers: Vec<&Effect> = effects
        .iter()
        .filter(|effect| {
            effect.method == "sendMessage"
                && (effect.body["reply_parameters"]["message_id"] == 31
                    || effect.body["reply_parameters"]["message_id"] == 32)
        })
        .collect();
    assert_eq!(answers.len(), 2, "{effects:?}");
    let cards: Vec<&&Effect> = answers
        .iter()
        .filter(|effect| {
            effect.body["text"]
                .as_str()
                .unwrap()
                .contains("AI 攔截廣告")
        })
        .collect();
    assert_eq!(cards.len(), 1, "{answers:?}");
    let said = answers
        .iter()
        .find(|effect| {
            !effect.body["text"]
                .as_str()
                .unwrap()
                .contains("AI 攔截廣告")
        })
        .expect("the other trial's answer");
    let text = said.body["text"].as_str().unwrap();
    assert!(
        text.contains("AI 審核測試") && text.contains("已經處置過了"),
        "{text}"
    );
    assert!(said.body.get("reply_markup").is_none());

    // Freed as a mistake: the same words tried in reply are not acted on.
    e.handle(&click(41, ADMIN, "ai:unban:42"), AT).await?;
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 1));
    e.handle(&trying(51, ADMIN, "测", &posted(47, 45, ad, AT - 1)), AT)
        .await?;
    let effects = run_reviews(&e).await?;
    let said = effects
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 51)
        .expect("the freed words' answer");
    assert!(
        said.body["text"]
            .as_str()
            .unwrap()
            .contains("正常（不送審）"),
        "{:?}",
        said.body
    );
    assert_eq!(asked(&api, "banChatMember").len(), 1);
    assert!(blocks(&e, 45).await?.is_empty());
    Ok(())
}

/// 「各群開關，預設開」: the AI 審核 page shows the switch and says what a
/// trial in reply does; a group whose settings were kept before there was
/// this one has it on; turned off, a trial in reply only reports, as it did;
/// and 「测 文字」 only reports either way, a reply or not.
#[tokio::test]
async fn the_group_turns_acting_on_a_trial_off_and_the_text_form_only_reports() -> Result<()> {
    let ad = "buy now";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    // Settings kept before there was the switch: on.
    e.db.put_settings(&e.scope(CHAT), "ai", &json!({"enabled":true}))
        .await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(settings.test_acts);
    let open = |id: i64| private_click(id, OWNER, &format!("m:{CHAT}:ai"));
    let page = e.handle(&open(1), AT).await?;
    assert!(
        screen_of(&page).contains(&format!("\"f:{CHAT}:ai:test_acts\"")),
        "{}",
        screen_of(&page)
    );
    let text = drawn(&page, &api);
    assert!(
        text.contains("測到廣告直接處置: ✅ 開啟") && text.contains("測到廣告直接處置（開啟）"),
        "{text}"
    );

    // 「测 文字」 only reports, sent as a reply too.
    e.handle(&message(21, ADMIN, &format!("测 {ad}")), AT)
        .await?;
    let mut worded = trying(22, ADMIN, "", &posted(27, MEMBER, ad, AT - 1));
    worded.message.as_mut().unwrap().text = Some(format!("測 {ad}"));
    e.handle(&worded, AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(methods(&effects), vec!["sendMessage", "sendMessage"]);
    for report in &effects {
        let text = report.body["text"].as_str().unwrap();
        assert!(
            text.contains("AI 審核測試") && text.contains("95%") && !text.contains("處置"),
            "{text}"
        );
        assert!(report.body.get("reply_markup").is_none());
    }
    assert!(asked(&api, "banChatMember").is_empty());

    // Off: a trial in reply only reports, with no button.
    e.handle(
        &private_click(31, OWNER, &format!("f:{CHAT}:ai:test_acts")),
        AT,
    )
    .await?;
    let settings: ai::Settings = e.db.settings(&e.scope(CHAT), "ai").await?;
    assert!(!settings.test_acts);
    let text = drawn(&e.handle(&open(32), AT).await?, &api);
    assert!(
        text.contains("測到廣告直接處置: ❌ 關閉") && text.contains("不刪除、不封禁、不學習"),
        "{text}"
    );
    e.handle(
        &trying(41, ADMIN, "测", &posted(27, MEMBER, ad, AT - 1)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    let report = effects
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 41)
        .expect("the trial's report");
    let text = report.body["text"].as_str().unwrap();
    assert!(
        text.contains("AI 審核測試") && text.contains("95%") && !text.contains("處置"),
        "{text}"
    );
    assert!(report.body.get("reply_markup").is_none());
    assert!(asked(&api, "banChatMember").is_empty());
    assert!(asked(&api, "deleteMessages").is_empty());
    assert_eq!(memory::size(&e.db, &e.tenant).await?, (0, 0));
    assert!(blocks(&e, MEMBER).await?.is_empty());

    // The switch on in a group whose AI review is off: a trial is the tool
    // it was there, and only reports.
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: false,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &trying(51, ADMIN, "测", &posted(27, MEMBER, ad, AT - 1)),
        AT,
    )
    .await?;
    let effects = run_reviews(&e).await?;
    let report = effects
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 51)
        .expect("the trial's report");
    let text = report.body["text"].as_str().unwrap();
    assert!(
        text.contains("AI 審核測試") && text.contains("95%") && !text.contains("處置"),
        "{text}"
    );
    assert!(report.body.get("reply_markup").is_none());
    assert!(asked(&api, "banChatMember").is_empty());
    assert!(blocks(&e, MEMBER).await?.is_empty());
    Ok(())
}

/// A message of `from`'s as the platform sends it, sent at `date`.
fn sent(id: i64, from: i64, text: &str, date: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":posted(id, from, text, date)})).unwrap()
}
/// `from`'s reply to the message `root` (of 43's), in its thread.
fn in_thread(id: i64, from: i64, text: &str, root: i64) -> Update {
    let mut message = posted(id, from, text, AT);
    message["reply_to_message"] = posted(root, 43, "earlier", AT);
    message["message_thread_id"] = json!(root);
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
/// 「測」 answering a message already deleted, as the platform sends it then
/// (補五十二): with the message's thread, and not the message.
fn on_deleted(id: i64, from: i64, word: &str, thread: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Admin"},
        "text":word,"message_thread_id":thread}}))
    .unwrap()
}
/// The group asks for a username to speak: a member without one is taken
/// down at once and no review follows, as 10-20's ad was by 必須訂閱頻道.
async fn usernames_required(e: &Engine) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "speak",
        &SpeakSettings {
            enabled: true,
            require_username: true,
            ..Default::default()
        },
    )
    .await
}
/// `update` as the bot meets it at `at`: kept in its inbox, handled, and
/// what it asked for sent, the platform saying done.
async fn received(e: &Engine, update: &Update, at: i64) -> Result<()> {
    e.db.receive_at_ms(&e.tenant, update, at * 1000).await?;
    let effects = e.handle(update, at).await?;
    deliver(e, update.update_id, &effects, at).await
}
/// The trials queued so far.
async fn trials(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='ai_review' AND body LIKE '%\"test\":true%'",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}
/// What 「測」 gets when nothing can be tried (補五十二, the user: 「對不上就
/// 回一句『被回复的消息已删除』」): that one line, answering it, gone in 15
/// seconds.
fn said_gone(effects: &[Effect], asked: i64) {
    assert_eq!(methods(effects), vec!["sendMessage"], "{effects:?}");
    assert_eq!(effects[0].body["text"], "被回覆的訊息已刪除。");
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], asked);
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
}

/// 補五十二 (10-20): an operator's phone still showed an ad the bot had
/// deleted an hour before; the 「測」 answering it came with the ad's thread
/// and not the ad, and nothing was said. The user: 「若討論串編號指向機器人自
/// 己刪過的訊息，就用存下的原文照常試判，卡片標出判的是誰、哪一句」. The
/// trial reads the bot's copy and goes as one in reply goes; the card says
/// the message was gone, whose it was and which words were judged.
#[tokio::test]
async fn a_trial_of_a_message_the_bot_deleted_reads_the_copy_it_kept() -> Result<()> {
    let ad = "全国可发，招代理，日赚 888u";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    usernames_required(&e).await?;
    received(&e, &sent(27, MEMBER, ad, AT - 1), AT - 1).await?;
    // Taken down at once by the rule, and no review follows.
    assert!(
        asked(&api, "deleteMessage")
            .iter()
            .any(|body| body["message_id"] == 27)
    );
    assert!(review_jobs(&e).await?.is_empty());
    assert!(
        e.handle(&on_deleted(31, ADMIN, "測", 27), AT)
            .await?
            .is_empty()
    );
    let effects = run_reviews(&e).await?;
    assert_eq!(
        methods(&effects),
        vec!["banChatMember", "sendMessage", "deleteMessages"]
    );
    assert_eq!(effects[0].body["user_id"], MEMBER);
    assert_eq!(effects[0].body["_manual_moderation"]["actor"], ADMIN);
    let card = effects[1].body["text"].as_str().unwrap();
    assert!(
        card.contains("AI 攔截廣告")
            && card.contains("95%")
            && card.contains("tg://user?id=42\"")
            && card.contains("的測試")
            && card.contains("被測訊息: 已被機器人刪除，依機器人存下的原文判定")
            && card.contains(&format!("「{ad}」")),
        "{card}"
    );
    assert_eq!(effects[1].body["reply_parameters"]["message_id"], 31);
    // What of the member's the bot saw goes, the ad among it (gone already).
    assert_eq!(effects[2].body["message_ids"], json!([27]));
    let noted = blocks(&e, MEMBER).await?;
    assert_eq!(
        (&noted[0]["message"], &noted[0]["trial"], &noted[0]["text"]),
        (&json!(27), &json!(ADMIN), &json!(ad))
    );
    // Once for the message: a second 「測」 only says so.
    e.handle(&on_deleted(32, ADMIN, "测", 27), AT).await?;
    let again = run_reviews(&e).await?;
    let report = again
        .iter()
        .find(|effect| effect.body["reply_parameters"]["message_id"] == 32)
        .expect("the second trial's report");
    let text = report.body["text"].as_str().unwrap();
    assert!(
        text.contains("已經處置過了") && text.contains("被測訊息"),
        "{text}"
    );
    assert_eq!(asked(&api, "banChatMember").len(), 1);
    Ok(())
}

/// No ad by the AI: the report names whose the deleted message was and its
/// words, since nobody can see it any more, and 「🚫 這是廣告」 bans as for a
/// message in reply.
#[tokio::test]
async fn a_deleted_message_the_ai_finds_no_ad_in_is_named_on_the_report() -> Result<()> {
    let words = "今天的新闻看了吗";
    let (e, _) = setup(Some(fake(&[(words, 0.1)], &[]))).await?;
    usernames_required(&e).await?;
    received(&e, &sent(27, MEMBER, words, AT - 1), AT - 1).await?;
    e.handle(&on_deleted(31, ADMIN, "测", 27), AT).await?;
    let effects = run_reviews(&e).await?;
    assert_eq!(methods(&effects), vec!["sendMessage"]);
    let report = effects[0].body["text"].as_str().unwrap();
    assert!(
        report.contains("AI 審核測試")
            && report.contains("被測訊息: 已被機器人刪除，依機器人存下的原文判定")
            && report
                .contains("發送者: <a href=\"tg://user?id=42\">Spam&lt;mer</a> (<code>42</code>)")
            && report.contains(&format!("內容: 「{words}」"))
            && report.contains("10%")
            && report.contains("AI 沒有判成廣告，未處置"),
        "{report}"
    );
    let (_, data) = only_button(&effects[0]);
    assert_eq!(data, "ai:mark:42:31");
    let pressed = e.handle(&report_click(33, ADMIN, &data), AT).await?;
    assert_eq!(
        methods(&pressed),
        vec![
            "answerCallbackQuery",
            "banChatMember",
            "editMessageText",
            "deleteMessages"
        ]
    );
    assert_eq!(pressed[1].body["user_id"], MEMBER);
    assert_eq!(blocks(&e, MEMBER).await?[0]["message"], 27);
    Ok(())
}

/// What cannot be matched is tried on nobody: a message the bot never saw,
/// one it saw but did not delete, one whose thread holds another message
/// the bot deleted (the one answered could be that one), and one older
/// than a trial reaches back. Each 「測」 gets the one line. A topic of a
/// forum, where every message names its topic, is not such an answer.
#[tokio::test]
async fn a_deleted_message_that_cannot_be_matched_is_only_said_to_be_gone() -> Result<()> {
    let ad = "全国可发，招代理，日赚 888u";
    let (e, api) = setup(Some(fake(&[(ad, 0.95)], &[]))).await?;
    usernames_required(&e).await?;
    said_gone(&e.handle(&on_deleted(31, ADMIN, "測", 999), AT).await?, 31);
    // A member with a username speaks freely: the message stays.
    let mut kept = sent(26, MEMBER, "hello there", AT - 5);
    kept.message
        .as_mut()
        .unwrap()
        .from
        .as_mut()
        .unwrap()
        .username = "kept".into();
    received(&e, &kept, AT - 5).await?;
    said_gone(&e.handle(&on_deleted(32, ADMIN, "测", 26), AT).await?, 32);
    received(&e, &sent(27, 43, ad, AT - 4), AT - 4).await?;
    received(&e, &in_thread(28, 44, "也加我", 27), AT - 3).await?;
    said_gone(&e.handle(&on_deleted(33, ADMIN, "測", 27), AT).await?, 33);
    let old = AT - 49 * 3600;
    received(&e, &sent(25, 45, ad, old), old).await?;
    said_gone(&e.handle(&on_deleted(34, ADMIN, "測", 25), AT).await?, 34);
    // The bot deleted all but the message that stayed.
    let deleted: Vec<i64> = asked(&api, "deleteMessage")
        .iter()
        .filter_map(|body| body["message_id"].as_i64())
        .collect();
    assert!(
        [25, 27, 28].iter().all(|id| deleted.contains(id)) && !deleted.contains(&26),
        "{deleted:?}"
    );
    assert_eq!(trials(&e).await?, 0);
    assert!(asked(&api, "banChatMember").is_empty());
    // The same ad alone in its thread is tried.
    received(&e, &sent(29, 46, ad, AT - 2), AT - 2).await?;
    assert!(
        e.handle(&on_deleted(36, ADMIN, "測", 29), AT)
            .await?
            .is_empty()
    );
    assert_eq!(trials(&e).await?, 1);
    let mut topic = on_deleted(35, ADMIN, "測", 27);
    topic
        .message
        .as_mut()
        .unwrap()
        .extra
        .insert("is_topic_message".into(), json!(true));
    assert!(e.handle(&topic, AT).await?.is_empty());
    assert_eq!(trials(&e).await?, 1);
    Ok(())
}
