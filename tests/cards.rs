//! Group cards (A2): each group's own titles (09-28: a title is plain text;
//! with one a member is VIP, without one 普通), layouts and artwork, the
//! @mention trigger with scope/trigger/cooldown rules, what a card detects on
//! its own, the upgrade from the tenant-wide tiers, and the management menus.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        cards::{self, CardSettings},
        engine::Engine,
        lang, settings,
    },
    content::card::{self, Style},
    content::welcome,
    db::Database,
    model::{Effect, Update, User},
    moderation::identity::IdentityClient,
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Group ids as long as the platform's, so callback lengths are real.
const CHAT: i64 = -1001234567890;
const OTHER: i64 = -1009876543210;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
/// An administrator of OTHER only.
const OTHER_ADMIN: i64 = 8;
/// The bot's owner, who is in neither group. OWNER created both and each
/// has its administrator; all three are on the bot's 授權名單, so each
/// operates the bot where the platform has them an administrator (第四組).
const BOSS: i64 = 900;
const MEMBER: i64 = 42;

#[derive(Default)]
struct Api {
    /// Member records by (chat, user), over the defaults below.
    members: Mutex<HashMap<(i64, i64), Value>>,
    /// Members the platform gives no answer about (a failed connection).
    unreachable: Mutex<Vec<i64>>,
    calls: Mutex<Vec<(String, Value)>>,
    file: Mutex<Option<Vec<u8>>>,
}
impl Api {
    fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }
    /// Member lookups about one user.
    fn lookups(&self, user: i64) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == "getChatMember" && b["user_id"] == user)
            .count()
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                if self.unreachable.lock().unwrap().contains(&user) {
                    return Err(ApiError::Transport);
                }
                if let Some(member) = self.members.lock().unwrap().get(&(chat, user)) {
                    return Ok(member.clone());
                }
                match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | 99 => {
                        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"user":{"id":user}})
                    }
                    OTHER_ADMIN if chat == OTHER => {
                        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"user":{"id":user}})
                    }
                    _ => json!({"status":"member","user":{"id":user}}),
                }
            }
            "getChat" => json!({"id":chat,"type":"supergroup",
                "title":if chat == OTHER { "乙群" } else { "甲群" }}),
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            "sendMessage" | "editMessageText" | "sendPhoto" => {
                json!({"message_id":500,"date":AT,"chat":{"id":chat}})
            }
            _ => json!(true),
        })
    }
    async fn download(&self, _: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        self.file
            .lock()
            .unwrap()
            .clone()
            .ok_or(ApiError::InvalidResponse)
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", BOSS.to_string()) });
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    setup_with(None).await
}
/// `setup` with a lookup service for @usernames the bot has not seen.
async fn setup_with(identity: Option<IdentityClient>) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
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
        identity,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    gouer::bot::operators::add(&e.db, &e.tenant, OWNER, BOSS, AT).await?;
    for (chat, admin) in [(CHAT, ADMIN), (OTHER, OTHER_ADMIN)] {
        e.bind(chat, OWNER).await?;
        // Each group's administrator manages it (授權名單, where they
        // administer) and calls cards up there (名片呼叫名單, 1.1).
        // Everyone mentioned gets a card, as before 09-30 (`listed_only`
        // has its own test).
        gouer::bot::operators::add(&e.db, &e.tenant, admin, BOSS, AT).await?;
        e.db.put_settings(
            &e.scope(chat),
            "card",
            &CardSettings {
                enabled: true,
                trigger_users: vec![admin],
                // The list decides here (`everyone_calls` has its own test).
                everyone_calls: false,
                listed_only: false,
                ..Default::default()
            },
        )
        .await?;
    }
    Ok((e, api))
}
fn mention_in(id: i64, chat: i64, from: i64, target: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":chat,"type":"supergroup","title":"甲群"},"from":{"id":from,"first_name":"A"},"text":"X",
        "entities":[{"type":"text_mention","offset":0,"length":1,"user":{"id":target,"first_name":"Target","username":"tgt"}}]}})).unwrap()
}
fn mention(id: i64, from: i64, target: i64) -> Update {
    mention_in(id, CHAT, from, target)
}
fn at_username(id: i64, from: i64, name: &str) -> Update {
    let text = format!("@{name}");
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"A"},"text":text,
        "entities":[{"type":"mention","offset":0,"length":text.chars().count()}]}})).unwrap()
}
fn reply(id: i64, from: i64, text: &str, target: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"A"},"text":text,
        "reply_to_message":{"message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":target,"first_name":"T"},"text":"hi"}}})).unwrap()
}
/// A member's post in a group at `date` (the time it is recorded under).
fn post(id: i64, chat: i64, from: Value, date: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":date,"chat":{"id":chat,"type":"supergroup"},"from":from,"text":"hello"});
    if let (Some(message), Some(extra)) = (message.as_object_mut(), extra.as_object()) {
        message.extend(extra.clone());
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn callback(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"A"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"A"},"text":text}})).unwrap()
}
/// The bookkeeping of every queued card photo, oldest first.
async fn queued(e: &Engine) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND state='pending' ORDER BY due_at,id",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|b| serde_json::from_str::<Value>(&b).ok())
        .filter(|v| v["method"] == "sendPhoto")
        .map(|v| {
            assert!(v["body"].get("caption").is_none(), "cards carry no caption");
            let mut card = v["body"]["_card"].clone();
            card["chat"] = v["body"]["chat_id"].clone();
            card
        })
        .collect())
}
/// Queued card photos: (chat, "name|title", layout), a member without a
/// title as 「-」.
async fn photos(e: &Engine) -> Result<Vec<(i64, String, String)>> {
    Ok(queued(e)
        .await?
        .into_iter()
        .map(|card| {
            (
                card["chat"].as_i64().unwrap(),
                format!(
                    "{}|{}",
                    card["name"].as_str().unwrap(),
                    card["title"].as_str().unwrap_or("-")
                ),
                card["style"].as_str().unwrap().to_owned(),
            )
        })
        .collect())
}
/// The page a click lands on: (text, buttons).
fn page_of(effects: &[Effect]) -> (String, String) {
    let page = effects
        .iter()
        .rev()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("a page");
    (
        page.body["text"].as_str().unwrap_or_default().to_owned(),
        page.body["reply_markup"].to_string(),
    )
}
/// Every button's callback on the pages among `effects`, none past 64 bytes.
fn callbacks(effects: &[Effect]) -> Vec<String> {
    let found: Vec<String> = effects
        .iter()
        .flat_map(|x| {
            x.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .flat_map(|row| row.as_array().cloned().unwrap_or_default())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect();
    for data in &found {
        assert!(data.len() <= 64, "{data}: {} bytes", data.len());
    }
    found
}
/// The answer shown for a click, if it says anything.
fn answer(effects: &[Effect]) -> Value {
    effects
        .iter()
        .find(|x| x.method == "answerCallbackQuery")
        .map(|x| x.body.clone())
        .expect("an answer")
}
/// Whether a click answers with text: a private menu's click is acknowledged
/// at pickup, so such an answer would never show (see `ui::early_ack`).
fn alerted(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|x| x.method == "answerCallbackQuery" && x.body.get("text").is_some())
}
async fn audits(e: &Engine, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action=?"),
    )
    .bind(&e.tenant)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
/// The owner reads Simplified Chinese.
async fn simplified(e: &Engine) -> Result<()> {
    save(e, json!({"id":OWNER,"is_bot":false,"first_name":"O"})).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await
}
async fn save(e: &Engine, user: Value) -> Result<()> {
    let user: User = serde_json::from_value(user)?;
    e.db.save_user(&e.tenant, &user).await
}
/// A lookup service that knows `lurker_NN` as user 500 + NN and answers
/// after `delay`; it keeps the usernames it was asked about.
struct Lookup {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Lookup {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn lookup_service(delay: Duration) -> Result<Lookup> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = asked.clone();
    let answer =
        move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
            let seen = seen.clone();
            async move {
                let name = query.get("username").cloned().unwrap_or_default();
                seen.lock().unwrap().push(name.clone());
                tokio::time::sleep(delay).await;
                let number: i64 = name
                    .to_lowercase()
                    .trim_start_matches("lurker_")
                    .parse()
                    .unwrap_or(0);
                axum::Json(json!({"user_id": 500 + number}))
            }
        };
    let router = axum::Router::new().route("/getuserfull", axum::routing::get(answer));
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    Ok(Lookup { base, asked, task })
}

#[tokio::test]
async fn mention_by_an_admin_queues_a_card_once_per_cooldown_window() -> Result<()> {
    let (e, _) = setup().await?;
    e.handle(&mention(1, ADMIN, MEMBER), AT).await?;
    e.handle(&mention(2, ADMIN, MEMBER), AT + 5).await?;
    let cards = photos(&e).await?;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0].0, CHAT);
    assert_eq!(cards[0].1, "Target|-");
    // After the window another card may go out; a member cannot trigger.
    e.handle(&mention(3, ADMIN, MEMBER), AT + 40).await?;
    assert_eq!(photos(&e).await?.len(), 2);
    e.handle(&mention(4, MEMBER, ADMIN), AT + 80).await?;
    assert_eq!(photos(&e).await?.len(), 2);
    // 1.1: the old 「everyone」 choice no longer opens it; the list does.
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            trigger: "all".into(),
            trigger_users: vec![ADMIN],
            everyone_calls: false,
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&mention(5, MEMBER, ADMIN), AT + 120).await?;
    assert_eq!(photos(&e).await?.len(), 2);
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            trigger_users: vec![ADMIN, MEMBER],
            everyone_calls: false,
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&mention(7, MEMBER, ADMIN), AT + 160).await?;
    assert_eq!(photos(&e).await?.len(), 3);
    // Disabled: nothing.
    e.db.put_settings(&e.scope(CHAT), "card", &CardSettings::default())
        .await?;
    e.handle(&mention(6, ADMIN, MEMBER), AT + 200).await?;
    assert_eq!(photos(&e).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn username_mentions_resolve_known_users_but_never_the_bot_itself() -> Result<()> {
    let (e, api) = setup().await?;
    // Unknown @name: nobody to draw.
    e.handle(&at_username(1, ADMIN, "someone_new"), AT).await?;
    assert!(photos(&e).await?.is_empty());
    // A user the bot has seen (any message) is resolvable by username.
    e.handle(
        &post(
            2,
            CHAT,
            json!({"id":MEMBER,"first_name":"Mem","username":"MemberName"}),
            AT,
            json!({}),
        ),
        AT,
    )
    .await?;
    e.handle(&at_username(3, ADMIN, "membername"), AT + 1)
        .await?;
    let cards = photos(&e).await?;
    assert_eq!(cards.len(), 1);
    assert!(cards[0].1.starts_with("Mem|"));
    // @ the bot itself (the AI assistant's cue, 09-28): no card, and nothing
    // asked about the bot, even when it is among the users seen.
    save(
        &e,
        json!({"id":99,"is_bot":true,"first_name":"Bot","username":"test_bot"}),
    )
    .await?;
    e.handle(&at_username(4, ADMIN, "test_bot"), AT + 100)
        .await?;
    e.handle(&at_username(5, OWNER, "Test_Bot"), AT + 200)
        .await?;
    assert_eq!(photos(&e).await?.len(), 1);
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, b)| m == "getUserProfilePhotos" && b["user_id"] == 99)
    );
    Ok(())
}

#[tokio::test]
async fn titles_are_set_by_username_or_id_lines_and_cleared_with_a_dash() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    simplified(&e).await?;
    save(
        &e,
        json!({"id":43,"is_bot":false,"first_name":"Bea","username":"bea_w"}),
    )
    .await?;
    // The 尊贵 list (1.1), empty, with 设为尊贵／头衔 and the 普通 list
    // (09-30).
    let list = e
        .handle(&callback(1, OWNER, &format!("cardn:{CHAT}:0")), AT)
        .await?;
    let (text, _) = page_of(&list);
    assert!(
        text.contains("尊贵用户") && text.contains("还没有"),
        "{text}"
    );
    assert!(callbacks(&list).contains(&format!("cardn:{CHAT}:reg:0")));
    assert!(callbacks(&list).contains(&format!("cardn:{CHAT}:set")));
    // The prompt names the formats and the actor's own id.
    let prompt = e
        .handle(&callback(2, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let (text, _) = page_of(&prompt);
    assert!(
        text.contains("@用户名 头衔") && text.contains(&OWNER.to_string()),
        "{text}"
    );
    callbacks(&prompt);
    // Several lines at once: each is set, or says why not.
    let lines = [
        "@bea_w 工程师",
        "42 老板",
        "@nobody_here 路人",
        "44 这个头衔超过二十个字一二三四五六七八九十甲乙",
        "abc 头衔",
        "45",
    ];
    let result = e.handle(&private(3, OWNER, &lines.join("\n")), AT).await?;
    let (text, buttons) = page_of(&result);
    assert!(
        text.contains("已设为尊贵 1 人、设置头衔 2 笔、清除头衔 0 笔、失败 3 行"),
        "{text}"
    );
    assert!(text.contains("@bea_w → 工程师"), "{text}");
    // A member alone (1.1): made 尊贵, without a title.
    assert!(text.contains("已设为尊贵"), "{text}");
    for (line, why) in [
        (3, "找不到这个用户名"),
        (4, "头衔最多 20 个字"),
        (5, "格式不对"),
    ] {
        assert!(
            text.lines()
                .any(|l| l.contains(&format!("第 {line} 行")) && l.contains(why)),
            "line {line}: {text}"
        );
    }
    assert!(buttons.contains(&format!("cardn:{CHAT}:set")));
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_none()
    );
    assert_eq!(
        cards::title(&e.db, &scope, 43).await?.as_deref(),
        Some("工程师")
    );
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("老板")
    );
    assert!(cards::title(&e.db, &scope, 44).await?.is_none());
    assert_eq!(cards::title(&e.db, &scope, 45).await?.as_deref(), Some(""));
    let set = audits(&e, "card_title_set").await?;
    assert_eq!(set.len(), 2);
    let bea = set.iter().find(|a| a["target"] == 43).unwrap();
    assert_eq!(bea["title"], "工程师");
    assert_eq!(bea["previous"], Value::Null);
    // 「-」 clears the title, the member stays 尊贵 (1.1); a new title
    // replaces the old one; clearing nobody's title is said, not counted.
    e.handle(&callback(4, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let result = e
        .handle(&private(5, OWNER, "@bea_w -\n42 大老板\n46 -"), AT + 5)
        .await?;
    let (text, _) = page_of(&result);
    assert!(
        text.contains("已设为尊贵 0 人、设置头衔 1 笔、清除头衔 1 笔、失败 0 行"),
        "{text}"
    );
    assert!(text.contains("本来就没有头衔"), "{text}");
    assert_eq!(cards::title(&e.db, &scope, 43).await?.as_deref(), Some(""));
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("大老板")
    );
    let cleared = audits(&e, "card_title_cleared").await?;
    assert_eq!(cleared.len(), 1);
    assert_eq!(
        (&cleared[0]["target"], &cleared[0]["previous"]),
        (&json!(43), &json!("工程师"))
    );
    assert!(
        audits(&e, "card_title_set")
            .await?
            .iter()
            .any(|a| a["target"] == MEMBER && a["title"] == "大老板" && a["previous"] == "老板")
    );
    // More than 50 lines at once is refused whole.
    e.handle(&callback(6, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let many: Vec<String> = (0..51).map(|i| format!("{} 头衔", 1000 + i)).collect();
    assert!(
        e.handle(&private(7, OWNER, &many.join("\n")), AT)
            .await
            .is_err()
    );
    assert!(cards::title(&e.db, &scope, 1000).await?.is_none());
    settings::cancel(&e.db, &e.tenant, OWNER).await?;
    // Not allowed to operate the bot: no page, no prompt; someone listed
    // who left the group since opening the prompt changes nothing (asked
    // live, 1.1).
    assert!(
        e.handle(&callback(8, MEMBER, &format!("cardn:{CHAT}:set")), AT)
            .await
            .is_err()
    );
    assert!(
        e.handle(&callback(9, MEMBER, &format!("cardn:{CHAT}:0")), AT)
            .await
            .is_err()
    );
    e.handle(&callback(10, ADMIN, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    api.members
        .lock()
        .unwrap()
        .insert((CHAT, ADMIN), json!({"status":"left","user":{"id":ADMIN}}));
    assert!(
        e.handle(&private(11, ADMIN, "42 被改掉"), AT)
            .await
            .is_err()
    );
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("大老板")
    );
    // 设为普通 from the list asks first; the confirmation carries the entry's
    // time, so a page older than the entry removes nothing.
    let list = e
        .handle(&callback(12, OWNER, &format!("cardn:{CHAT}:0")), AT)
        .await?;
    // 10-19: the member is a button only; the text no longer lists them.
    let (text, buttons) = page_of(&list);
    assert!(!text.contains("大老板"), "{text}");
    assert!(buttons.contains("大老板"), "{buttons}");
    assert!(callbacks(&list).contains(&format!("cardn:{CHAT}:rm:{MEMBER}:0")));
    let confirm = e
        .handle(
            &callback(13, OWNER, &format!("cardn:{CHAT}:rm:{MEMBER}:0")),
            AT,
        )
        .await?;
    let stale = format!("cardn:{CHAT}:rmy:{MEMBER}:{}:0", AT + 5);
    assert!(callbacks(&confirm).contains(&stale), "{confirm:?}");
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_some());
    cards::set_title(&e.db, &scope, MEMBER, "新头衔", OWNER, AT + 30).await?;
    let refused = e.handle(&callback(14, OWNER, &stale), AT + 31).await?;
    // Said on the list itself: the click was acknowledged at pickup, so a
    // second answer (an alert) would never show.
    assert!(!alerted(&refused), "{refused:?}");
    let (text, buttons) = page_of(&refused);
    assert!(text.contains("页面已过期"), "{text}");
    assert!(buttons.contains("新头衔"), "{buttons}");
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("新头衔")
    );
    // The current page's confirmation removes it.
    e.handle(
        &callback(
            15,
            OWNER,
            &format!("cardn:{CHAT}:rmy:{MEMBER}:{}:0", AT + 30),
        ),
        AT + 32,
    )
    .await?;
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_none());
    assert_eq!(audits(&e, "card_title_cleared").await?.len(), 1);
    assert_eq!(audits(&e, "card_premium_removed").await?.len(), 1);
    // Its 🗑 on an older list: the list, saying the title is gone.
    let gone = e
        .handle(
            &callback(17, OWNER, &format!("cardn:{CHAT}:rm:{MEMBER}:0")),
            AT + 33,
        )
        .await?;
    assert!(!alerted(&gone), "{gone:?}");
    let (text, _) = page_of(&gone);
    assert!(
        text.contains("这位成员已经不是尊贵了") && text.contains("尊贵用户"),
        "{text}"
    );
    // The title list's clicks carry no alert, so the runtime acknowledges
    // them at pickup; a preview always answers with text (sent, or why
    // nothing was), so it answers from its handler.
    let early = |data: &str| {
        gouer::bot::ui::early_ack(callback(1, OWNER, data).callback_query.as_ref().unwrap())
    };
    for data in [
        format!("cardn:{CHAT}:0"),
        format!("cardn:{CHAT}:rm:{MEMBER}:0"),
        format!("cardn:{CHAT}:rmy:{MEMBER}:{AT}:0"),
    ] {
        assert!(early(&data), "{data}");
    }
    for data in [
        format!("cardp:{CHAT}:n"),
        format!("cardp:{CHAT}:v"),
        format!("cardp:{CHAT}"),
    ] {
        assert!(!early(&data), "{data}");
    }
    // The longest callbacks stay within the platform's 64 bytes: a
    // ten-digit member on page 99.
    cards::set_title(&e.db, &scope, 9_999_999_999, "VIP", OWNER, AT).await?;
    let confirm = e
        .handle(
            &callback(16, OWNER, &format!("cardn:{CHAT}:rm:9999999999:99")),
            AT,
        )
        .await?;
    assert!(
        callbacks(&confirm)
            .iter()
            .any(|c| c.starts_with(&format!("cardn:{CHAT}:rmy:9999999999:")))
    );
    Ok(())
}

#[tokio::test]
async fn setting_titles_asks_the_lookup_service_about_a_few_usernames_at_once() -> Result<()> {
    // 50 @usernames the bot has never seen while the lookup service hangs:
    // one after another they took up to 6 seconds each, 5 minutes in all,
    // past the inbox's limit on one update, with every chat waiting (09-28
    // review). Now at most MAX_TITLE_LOOKUPS distinct names are asked,
    // together, so the result comes within one lookup's time limit.
    let hung = lookup_service(Duration::from_secs(30)).await?;
    let (e, _) = setup_with(Some(IdentityClient::new(&hung.base, None)?)).await?;
    simplified(&e).await?;
    e.handle(&callback(1, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let mut lines: Vec<String> = (0..48).map(|i| format!("@lurker_{i:02} 会员")).collect();
    lines.push("@LURKER_00 -".into());
    lines.push(format!("{MEMBER} 老板"));
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        e.handle(&private(2, OWNER, &lines.join("\n")), AT),
    )
    .await
    .expect("the result within one lookup's time limit")?;
    assert!(started.elapsed() < Duration::from_secs(10));
    let asked = hung.asked.lock().unwrap().clone();
    assert!(
        !asked.is_empty() && asked.len() <= cards::MAX_TITLE_LOOKUPS,
        "{asked:?}"
    );
    let (text, _) = page_of(&result);
    assert!(
        text.contains("已设为尊贵 0 人、设置头衔 1 笔、清除头衔 0 笔、失败 49 行"),
        "{text}"
    );
    let line = |n: usize| {
        text.lines()
            .find(|l| l.contains(&format!("第 {n} 行")))
            .unwrap_or_default()
            .to_owned()
    };
    assert!(line(1).contains("找不到这个用户名"), "{text}");
    assert!(line(6).contains("改用用户ID"), "{text}");
    assert!(!line(6).contains("找不到这个用户名"), "{text}");
    assert_eq!(
        cards::title(&e.db, &e.scope(CHAT), MEMBER)
            .await?
            .as_deref(),
        Some("老板")
    );
    // A service that answers: each name is asked once whatever its case,
    // and the lines still apply in order.
    let quick = lookup_service(Duration::ZERO).await?;
    let (e, _) = setup_with(Some(IdentityClient::new(&quick.base, None)?)).await?;
    simplified(&e).await?;
    e.handle(&callback(1, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let result = e
        .handle(
            &private(
                2,
                OWNER,
                "@lurker_01 会员\n@LURKER_01 贵宾\n@lurker_02 会员",
            ),
            AT,
        )
        .await?;
    let (text, _) = page_of(&result);
    assert!(text.contains("设置头衔 3 笔"), "{text}");
    assert_eq!(quick.asked.lock().unwrap().len(), 2);
    assert_eq!(
        cards::title(&e.db, &e.scope(CHAT), 501).await?.as_deref(),
        Some("贵宾")
    );
    assert_eq!(
        cards::title(&e.db, &e.scope(CHAT), 502).await?.as_deref(),
        Some("会员")
    );
    Ok(())
}

#[tokio::test]
async fn a_long_title_result_still_fits_in_one_message() -> Result<()> {
    // 50 unseen usernames with long titles, read in English: each line fails
    // with the longest reason, and echoing them all in full passed the
    // platform's 4096 characters, so the whole result was refused (09-28
    // review).
    let (e, _) = setup().await?;
    save(&e, json!({"id":OWNER,"is_bot":false,"first_name":"O"})).await?;
    e.db.set_preferences(&e.tenant, OWNER, "en", "Asia/Shanghai")
        .await?;
    e.handle(&callback(1, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let lines: Vec<String> = (0..50)
        .map(|i| format!("@nobody_with_a_long_username_{i:02} Senior Engineer Lead"))
        .collect();
    let result = e.handle(&private(2, OWNER, &lines.join("\n")), AT).await?;
    let (text, _) = page_of(&result);
    let length = text.encode_utf16().count();
    assert!(length <= 4096, "{length} characters: {text}");
    assert!(
        text.contains("0 made VIP, 0 titles set, 0 cleared, 50 failed"),
        "{text}"
    );
    assert!(
        text.contains("Line 1「") && text.contains("more lines"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn removing_the_last_title_on_a_page_shows_the_last_page_left() -> Result<()> {
    // Eleven titles: the oldest is alone on the second page. Removing it
    // used to leave an empty page reading 「10」 and 「（还没有）」 at once
    // (09-28 review).
    let (e, _) = setup().await?;
    simplified(&e).await?;
    let scope = e.scope(CHAT);
    for n in 0..11 {
        cards::set_title(&e.db, &scope, 1000 + n, "会员", OWNER, AT + n).await?;
    }
    let second = e
        .handle(&callback(1, OWNER, &format!("cardn:{CHAT}:1")), AT + 20)
        .await?;
    let (text, buttons) = page_of(&second);
    assert!(text.contains("尊贵用户: 11"), "{text}");
    assert!(!text.contains("<code>1000</code>"), "{text}");
    assert!(
        buttons.contains(&format!("cardn:{CHAT}:rm:1000:1")),
        "{buttons}"
    );
    let removed = e
        .handle(
            &callback(2, OWNER, &format!("cardn:{CHAT}:rmy:1000:{AT}:1")),
            AT + 21,
        )
        .await?;
    assert!(cards::title(&e.db, &scope, 1000).await?.is_none());
    for page in [
        removed,
        e.handle(&callback(3, OWNER, &format!("cardn:{CHAT}:5")), AT + 22)
            .await?,
    ] {
        let (text, buttons) = page_of(&page);
        assert!(
            text.contains("尊贵用户: 10") && !text.contains("还没有"),
            "{text}"
        );
        assert_eq!(text.matches("<code>").count(), 0, "{text}");
        assert_eq!(
            buttons.matches(&format!("cardn:{CHAT}:rm:")).count(),
            10,
            "{buttons}"
        );
        assert!(
            buttons.contains(&format!("cardn:{CHAT}:rm:1010:0")),
            "{buttons}"
        );
        assert!(!buttons.contains("上一页"), "{buttons}");
    }
    Ok(())
}

#[tokio::test]
async fn a_group_holds_at_most_a_thousand_titles() -> Result<()> {
    // Titles had no limit per group: any id is accepted, so pasting random
    // ids over and over grew the table without end (09-28 review).
    let (e, _) = setup().await?;
    simplified(&e).await?;
    let scope = e.scope(CHAT);
    let rows: Vec<String> = (0..cards::MAX_TITLES)
        .map(|n| format!("('{}',{CHAT},{},'会员',{OWNER},{AT})", e.tenant, 10_000 + n))
        .collect();
    sqlx::query(&format!(
        "INSERT INTO card_titles (tenant,chat_id,user_id,title,set_by,updated_at) VALUES {}",
        rows.join(",")
    ))
    .execute(&e.db.pool)
    .await?;
    // Full: a new title is refused; changing or clearing one still works.
    assert!(
        cards::set_title(&e.db, &scope, MEMBER, "新人", OWNER, AT)
            .await
            .is_err()
    );
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_none());
    // In 设为尊贵 the full line says why and the others go on; a cleared
    // title leaves the member 尊贵 (1.1), so there is room only once one is
    // made regular again.
    e.handle(&callback(1, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let result = e
        .handle(
            &private(
                2,
                OWNER,
                &format!("{MEMBER} 新人\n10001 贵宾\n10002 -\n{MEMBER} 新人"),
            ),
            AT + 1,
        )
        .await?;
    let (text, _) = page_of(&result);
    assert!(
        text.contains("已设为尊贵 0 人、设置头衔 1 笔、清除头衔 1 笔、失败 2 行"),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|l| l.contains("第 1 行") && l.contains("1000")),
        "{text}"
    );
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_none());
    e.handle(&callback(3, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    let result = e.handle(&private(4, OWNER, "10002"), AT + 2).await?;
    let (text, _) = page_of(&result);
    assert!(
        text.contains("已设为普通 1 人、头衔变更 0 笔、失败 0 行"),
        "{text}"
    );
    e.handle(&callback(5, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    let result = e
        .handle(&private(6, OWNER, &format!("{MEMBER} 新人")), AT + 3)
        .await?;
    let (text, _) = page_of(&result);
    assert!(
        text.contains("已设为尊贵 0 人、设置头衔 1 笔、清除头衔 0 笔、失败 0 行"),
        "{text}"
    );
    assert_eq!(
        cards::title(&e.db, &scope, 10_001).await?.as_deref(),
        Some("贵宾")
    );
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("新人")
    );
    Ok(())
}

#[tokio::test]
async fn titles_belong_to_each_group_and_other_groups_cannot_change_them() -> Result<()> {
    let (e, _) = setup().await?;
    let (here, there) = (e.scope(CHAT), e.scope(OTHER));
    cards::set_title(&e.db, &here, MEMBER, "店长", OWNER, AT).await?;
    // The same member, a card in each group: VIP here, 普通 there.
    e.handle(&mention_in(1, CHAT, ADMIN, MEMBER), AT).await?;
    e.handle(&mention_in(2, OTHER, OTHER_ADMIN, MEMBER), AT)
        .await?;
    let cards = photos(&e).await?;
    let find = |chat: i64| cards.iter().find(|c| c.0 == chat).unwrap().clone();
    assert_eq!(
        (find(CHAT).1.as_str(), find(CHAT).2.as_str()),
        ("Target|店长", "black_gold")
    );
    assert_eq!(
        (find(OTHER).1.as_str(), find(OTHER).2.as_str()),
        ("Target|-", "glass")
    );
    // An administrator of the other group cannot see or change these.
    for (id, data) in [
        (3, format!("cardn:{CHAT}:0")),
        (4, format!("cardn:{CHAT}:set")),
        (5, format!("cardn:{CHAT}:rm:{MEMBER}:0")),
        (6, format!("cardn:{CHAT}:rmy:{MEMBER}:{AT}:0")),
        (7, format!("carda:{CHAT}:black_gold")),
        (8, format!("cardp:{CHAT}:v")),
        (9, format!("carda:{CHAT}:black_gold:lib")),
        (10, format!("carda:{CHAT}:black_gold:use:2")),
    ] {
        assert!(
            e.handle(&callback(id, OTHER_ADMIN, &data), AT)
                .await
                .is_err(),
            "{data}"
        );
    }
    assert_eq!(
        cards::title(&e.db, &here, MEMBER).await?.as_deref(),
        Some("店长")
    );
    // Their own group's titles are theirs to set, and stay there.
    e.handle(&callback(9, OTHER_ADMIN, &format!("cardn:{OTHER}:set")), AT)
        .await?;
    e.handle(&private(10, OTHER_ADMIN, &format!("{MEMBER} 路人甲")), AT)
        .await?;
    assert_eq!(
        cards::title(&e.db, &there, MEMBER).await?.as_deref(),
        Some("路人甲")
    );
    assert_eq!(
        cards::title(&e.db, &here, MEMBER).await?.as_deref(),
        Some("店长")
    );
    // Artwork too: uploaded here, not there.
    let art = image::RgbaImage::from_pixel(1280, 650, image::Rgba([9, 9, 9, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    art.write_to(&mut png, image::ImageFormat::Png)?;
    cards::put_art(
        &e.db,
        &here,
        "black_gold",
        "background",
        &png.into_inner(),
        AT,
    )
    .await?;
    assert!(
        cards::art(&e.db, &here, "black_gold")
            .await?
            .background
            .is_some()
    );
    assert!(
        cards::art(&e.db, &there, "black_gold")
            .await?
            .background
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn titled_members_get_the_vip_style_and_others_the_normal_style() -> Result<()> {
    let (e, _) = setup().await?;
    cards::set_title(&e.db, &e.scope(CHAT), MEMBER, "VIP", OWNER, AT).await?;
    cards::set_title(&e.db, &e.scope(OTHER), MEMBER, "VIP", OWNER, AT).await?;
    // Defaults: black-gold for a title, glass without.
    e.handle(&mention(1, ADMIN, MEMBER), AT).await?;
    e.handle(&mention(2, ADMIN, 43), AT).await?;
    let styles: Vec<(String, String)> = photos(&e).await?.into_iter().map(|c| (c.1, c.2)).collect();
    assert_eq!(
        styles,
        [
            ("Target|VIP".to_owned(), "black_gold".to_owned()),
            ("Target|-".to_owned(), "glass".to_owned())
        ]
    );
    // The page shows both layouts and opens each one's choices.
    let page = e
        .handle(&callback(3, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    let found = callbacks(&page);
    for field in ["style_normal", "style_vip"] {
        assert!(found.contains(&format!("f:{CHAT}:card:{field}")), "{field}");
    }
    let choices = e
        .handle(&callback(4, OWNER, &format!("f:{CHAT}:card:style_vip")), AT)
        .await?;
    let found = callbacks(&choices);
    for style in ["glass", "terminal", "black_gold", "gold_ring"] {
        assert!(
            found.contains(&format!("s:{CHAT}:card:style_vip:{style}")),
            "{style}"
        );
    }
    // Each group picks its own: here VIP on the gold ring, normal on terminal.
    e.handle(
        &callback(5, OWNER, &format!("s:{CHAT}:card:style_vip:gold_ring")),
        AT,
    )
    .await?;
    e.handle(
        &callback(6, OWNER, &format!("s:{CHAT}:card:style_normal:terminal")),
        AT,
    )
    .await?;
    assert!(
        e.handle(
            &callback(7, OWNER, &format!("s:{CHAT}:card:style_vip:neon")),
            AT
        )
        .await
        .is_err()
    );
    e.handle(&mention(8, ADMIN, MEMBER), AT + 60).await?;
    e.handle(&mention(9, ADMIN, 43), AT + 60).await?;
    e.handle(&mention_in(10, OTHER, OTHER_ADMIN, MEMBER), AT + 60)
        .await?;
    let styles: Vec<String> = photos(&e).await?.into_iter().map(|c| c.2).collect();
    assert_eq!(
        styles,
        ["black_gold", "glass", "gold_ring", "terminal", "black_gold"]
    );
    Ok(())
}

#[tokio::test]
async fn everyone_gets_a_card_whatever_scope_was_stored() -> Result<()> {
    // 09-28 (再改): 「有头衔才出」 is gone. Members without a title are 普通 and
    // get a card like everyone; a group that stored the option (or the older
    // 仅已定级) is read as everyone.
    let (e, _) = setup().await?;
    simplified(&e).await?;
    let scope = e.scope(CHAT);
    cards::set_title(&e.db, &scope, MEMBER, "店长", OWNER, AT).await?;
    for (n, old) in [(0, "titled"), (1, "ranked")] {
        let mut raw: Value = e.db.settings(&scope, "card").await?;
        raw["scope"] = json!(old);
        e.db.put_settings(&scope, "card", &raw).await?;
        let at = AT + 60 * n;
        e.handle(&mention(10 + n, ADMIN, 43), at).await?;
        e.handle(&mention(20 + n, ADMIN, MEMBER), at).await?;
        // Previews go out too, 普通 as well (it used to say none would).
        let sent = e
            .handle(&callback(30 + n, OWNER, &format!("cardp:{CHAT}:n")), at)
            .await?;
        assert_eq!(answer(&sent)["text"], "名片已发到私聊。", "{old}");
        assert!(answer(&sent).get("show_alert").is_none(), "{old}");
        // Kept as it was (the old choice, should it come back), not read.
        let shown = settings::current(&e.db, &scope, "card").await?;
        assert_eq!(shown["scope"], old);
    }
    let mut styles = photos(&e).await?;
    styles.sort();
    let card = |chat: i64, who: &str, style: &str| (chat, who.to_owned(), style.to_owned());
    assert_eq!(
        styles,
        [
            card(CHAT, "Target|-", "glass"),
            card(CHAT, "Target|-", "glass"),
            card(CHAT, "Target|店长", "black_gold"),
            card(CHAT, "Target|店长", "black_gold"),
            card(OWNER, "A|-", "glass"),
            card(OWNER, "A|-", "glass"),
        ]
    );
    // The page has no scope line or switch left, and an old page's switch
    // changes nothing.
    let page = e
        .handle(&callback(40, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    let (text, buttons) = page_of(&page);
    assert!(
        !text.contains("范围") && !text.contains("仅有头衔"),
        "{text}"
    );
    assert!(!buttons.contains("card:scope"), "{buttons}");
    let before: Value = e.db.settings(&scope, "card").await?;
    assert!(
        e.handle(
            &callback(41, OWNER, &format!("s:{CHAT}:card:scope:titled")),
            AT
        )
        .await
        .is_err()
    );
    let after: Value = e.db.settings(&scope, "card").await?;
    assert_eq!(before, after);
    // The VIP preview: the owner is not on the VIP list here, so a VIP
    // without a title stands in (1.1: the capsule reads 尊贵).
    let vip = e
        .handle(&callback(42, OWNER, &format!("cardp:{CHAT}:v")), AT + 200)
        .await?;
    assert!(
        answer(&vip)["text"]
            .as_str()
            .unwrap()
            .contains("以没有头衔的尊贵示范"),
        "{vip:?}"
    );
    let cards = queued(&e).await?;
    assert_eq!(
        (&cards[6]["chat"], &cards[6]["title"], &cards[6]["style"]),
        (&json!(OWNER), &json!(""), &json!("black_gold"))
    );
    // With a title of their own, previews show it.
    cards::set_title(&e.db, &scope, OWNER, "群主", OWNER, AT).await?;
    e.handle(&callback(43, OWNER, &format!("cardp:{CHAT}")), AT + 300)
        .await?;
    assert_eq!(queued(&e).await?[7]["title"], "群主");
    Ok(())
}

#[tokio::test]
async fn card_fields_are_detected_automatically() -> Result<()> {
    let (e, api) = setup().await?;
    const TARGET: i64 = 4242;
    // An administrator with a custom title.
    api.members.lock().unwrap().insert(
        (CHAT, ADMIN),
        json!({"status":"administrator","custom_title":"群管","can_delete_messages":true,"can_restrict_members":true,"user":{"id":ADMIN}}),
    );
    const DAY: i64 = 86_400;
    let day_ago = AT - DAY;
    let target = json!({"id":TARGET,"is_bot":false,"first_name":"Target","username":"tgt",
        "is_premium":true,"language_code":"zh-hans"});
    // Joined three days ago; posted here twice within 30 days, once 40 days
    // ago, and once in the other group.
    welcome::observe(
        &e.db,
        &e.scope(CHAT),
        &serde_json::from_value(target.clone())?,
        "甲群",
        AT - 3 * DAY,
        1,
        false,
    )
    .await?;
    e.handle(&post(1, CHAT, target.clone(), AT - 40 * DAY, json!({})), AT)
        .await?;
    e.handle(&post(2, OTHER, target.clone(), AT - 60, json!({})), AT)
        .await?;
    e.handle(&post(3, CHAT, target.clone(), AT - 10 * DAY, json!({})), AT)
        .await?;
    // The member has a tag (Bot API 9.5): their record carries it, and so
    // does their last post (sender_tag).
    api.members.lock().unwrap().insert(
        (CHAT, TARGET),
        json!({"status":"member","tag":"老顾客","user":{"id":TARGET}}),
    );
    e.handle(
        &post(
            4,
            CHAT,
            target.clone(),
            day_ago,
            json!({"sender_tag":"老顾客"}),
        ),
        AT,
    )
    .await?;
    // Past the member-record cache: the record is asked again for the card
    // (10-03 二修), once.
    let asked = api.lookups(TARGET);
    e.handle(&mention(5, ADMIN, TARGET), AT + 700).await?;
    assert_eq!(api.lookups(TARGET), asked + 1);
    let card = queued(&e).await?.pop().unwrap();
    let moment = |at: i64| {
        use chrono::TimeZone;
        let tz: chrono_tz::Tz = lang::default_timezone().parse().unwrap();
        tz.timestamp_opt(at, 0)
            .unwrap()
            .format("%Y.%m.%d %H:%M")
            .to_string()
    };
    assert_eq!(card["joined"], moment(AT - 3 * DAY));
    let details = &card["details"];
    assert_eq!(details["premium"], true);
    assert_eq!(details["language"], "zh-hans");
    assert_eq!(details["tag"], "老顾客");
    assert_eq!(details["messages"], 2, "{details}");
    assert_eq!(details["last_post"], moment(day_ago));
    assert_eq!(details["group"], "甲群");
    // An administrator's custom title (their member record, cached since
    // they asked for the card above) is the group tag; no extra platform
    // call for the card.
    let asked = api.count("getChatMember");
    e.handle(&mention(7, OWNER, ADMIN), AT + 800).await?;
    let card = queued(&e).await?.pop().unwrap();
    assert_eq!(card["details"]["tag"], "群管");
    assert!(
        api.count("getChatMember") <= asked + 1,
        "the owner's own check only"
    );
    // Nothing known: every field is 「-」 (none), the count 0; the group name
    // still shows.
    e.handle(&mention(8, ADMIN, 5555), AT + 900).await?;
    let card = queued(&e).await?.pop().unwrap();
    assert_eq!(card["joined"], Value::Null);
    let details = &card["details"];
    for field in ["language", "tag", "last_post"] {
        assert_eq!(details[field], Value::Null, "{field}");
    }
    assert_eq!(details["premium"], false);
    assert_eq!(details["messages"], 0);
    assert_eq!(details["group"], "甲群");
    // A member who left is not 「joined」 any more.
    welcome::leave(&e.db, &e.scope(CHAT), TARGET, AT + 950, 2).await?;
    e.handle(&mention(9, ADMIN, TARGET), AT + 1000).await?;
    assert_eq!(queued(&e).await?.pop().unwrap()["joined"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn group_reply_grading_is_gone() -> Result<()> {
    let (e, _) = setup().await?;
    for (id, words) in [
        (1, "定级 VIP"),
        (2, "定級 VIP"),
        (3, "取消定级"),
        (4, "取消定級"),
    ] {
        let effects = e.handle(&reply(id, OWNER, words, MEMBER), AT).await?;
        assert!(effects.is_empty(), "{words}: {effects:?}");
    }
    assert!(cards::title(&e.db, &e.scope(CHAT), MEMBER).await?.is_none());
    assert!(audits(&e, "card_grade").await?.is_empty());
    // The old tier menus are gone too.
    for data in [
        format!("cardt:{CHAT}:0"),
        format!("cardm:{CHAT}"),
        format!("cardy:{CHAT}:vip:glass"),
    ] {
        assert!(!cards::handles(&data), "{data}");
    }
    Ok(())
}

#[tokio::test]
async fn legacy_ranked_scope_and_style_are_converted() -> Result<()> {
    // Settings stored before 09-28: one layout for everyone, 仅已定级; and
    // the 「有头衔才出」 of 09-28, dropped the same day. The old scope is left
    // as stored and not read: everyone gets a card.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    for (stored, normal) in [
        (
            json!({"enabled":true,"scope":"ranked","style":"terminal"}),
            "terminal",
        ),
        (json!({"enabled":true,"scope":"titled"}), "glass"),
        (json!({"style":"glass"}), "glass"),
        // Black-gold was everyone's in the owner's groups: members without a
        // title get glass now.
        (json!({"style":"blackgold"}), "glass"),
        (json!({"style":"neon"}), "glass"),
        // Already converted: kept.
        (
            json!({"style":"blackgold","style_normal":"terminal"}),
            "terminal",
        ),
    ] {
        let mut upgraded = stored.clone();
        cards::upgrade(&mut upgraded);
        assert!(upgraded.get("style").is_none(), "{stored}");
        assert_eq!(upgraded.get("scope"), stored.get("scope"), "{stored}");
        e.db.put_settings(&scope, "card", &stored).await?;
        let card: CardSettings = e.db.settings(&scope, "card").await?;
        assert_eq!(
            (card.style_normal.as_str(), card.style_vip.as_str()),
            (normal, "black_gold"),
            "{stored}"
        );
        let shown = settings::current(&e.db, &scope, "card").await?;
        assert_eq!(shown["style_normal"], normal, "{stored}");
        assert!(shown.get("style").is_none(), "{stored}");
    }
    // A change through the page stores the converted fields.
    e.db.put_settings(
        &scope,
        "card",
        &json!({"enabled":true,"scope":"ranked","style":"terminal"}),
    )
    .await?;
    let page = e
        .handle(&callback(1, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    let (text, _) = page_of(&page);
    assert!(
        text.contains("終端") || text.contains("终端"),
        "the normal layout: {text}"
    );
    e.handle(
        &callback(2, OWNER, &format!("s:{CHAT}:card:style_vip:gold_ring")),
        AT,
    )
    .await?;
    let raw: Value = e.db.settings(&scope, "card").await?;
    assert_eq!(raw["style_normal"], "terminal");
    assert_eq!(raw["style_vip"], "gold_ring");
    assert_eq!(raw["scope"], "ranked", "{raw}");
    assert!(raw.get("style").is_none(), "{raw}");
    Ok(())
}

#[tokio::test]
async fn an_old_scope_survives_the_trigger_list_saving_the_whole_setting() -> Result<()> {
    // The trigger list's pages read the setting typed and write it back whole:
    // a key this version no longer reads (the old scope) is kept all the same.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "card",
        &json!({"enabled":true,"scope":"titled","trigger":"users","style":"terminal","listed_only":false}),
    )
    .await?;
    e.handle(&callback(1, OWNER, &format!("cardu:{CHAT}:add")), AT)
        .await?;
    e.handle(&private(2, OWNER, &MEMBER.to_string()), AT)
        .await?;
    let raw: Value = e.db.settings(&scope, "card").await?;
    assert_eq!(raw["trigger_users"], json!([MEMBER]), "{raw}");
    assert_eq!(raw["scope"], "titled", "{raw}");
    // The old single layout was converted, not kept beside the new one.
    assert_eq!(raw["style_normal"], "terminal", "{raw}");
    assert!(raw.get("style").is_none(), "{raw}");
    e.handle(
        &callback(3, OWNER, &format!("cardu:{CHAT}:rm:{MEMBER}")),
        AT,
    )
    .await?;
    let raw: Value = e.db.settings(&scope, "card").await?;
    assert_eq!(raw["trigger_users"], json!([]), "{raw}");
    assert_eq!(raw["scope"], "titled", "{raw}");
    // Still not read: everyone mentioned gets a card (the list is empty, so
    // the owner alone calls them up, 1.1).
    e.handle(&mention(5, OWNER, 43), AT).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    let raw: Value = e.db.settings(&scope, "card").await?;
    assert_eq!(raw["scope"], "titled", "{raw}");
    Ok(())
}

#[tokio::test]
async fn the_upgrade_copies_art_per_group_but_no_grades() -> Result<()> {
    // Schema 22 (0022_card_titles.sql): the tenant-wide artwork goes to every
    // group that stored card settings, the gold ring's under its new name; no
    // grade becomes a title; the old tables stay as they were.
    let (e, _) = setup().await?;
    let db = &e.db;
    let t = &e.tenant;
    const LEFT: i64 = -4123;
    const PLAIN: i64 = -1005;
    for (style, kind) in [("glass", "background"), ("blackgold", "overlay")] {
        sqlx::query(
            &db.sql(
                "INSERT INTO card_assets (tenant,style,kind,body,updated_at) VALUES (?,?,?,?,?)",
            ),
        )
        .bind(t)
        .bind(style)
        .bind(kind)
        .bind(format!("art-{style}"))
        .bind(AT)
        .execute(&db.pool)
        .await?;
    }
    sqlx::query(&db.sql("INSERT INTO card_tiers (tenant,tier_key,name,color,verified,sort_order,style) VALUES (?,'vip','VIP','#ffd166',1,2,'blackgold')"))
        .bind(t).execute(&db.pool).await?;
    sqlx::query(
        &db.sql(
            "INSERT INTO card_members (tenant,user_id,tier_key,updated_at) VALUES (?,?,'vip',?)",
        ),
    )
    .bind(t)
    .bind(MEMBER)
    .bind(AT)
    .execute(&db.pool)
    .await?;
    // LEFT upgraded to a supergroup (its settings stayed behind); PLAIN never
    // stored card settings.
    e.db.put_settings(
        &e.scope(LEFT),
        "card",
        &json!({"enabled":true,"listed_only":false}),
    )
    .await?;
    e.db.put_settings(&e.scope(PLAIN), "spam", &json!({"enabled":true}))
        .await?;
    sqlx::query(&db.sql("INSERT INTO chat_migrations (tenant,old_chat,new_chat,state,evidence,observed_at) VALUES (?,?,?,'applied','{}',?)"))
        .bind(t).bind(LEFT).bind(-1004123).bind(AT).execute(&db.pool).await?;
    // Run the migration's copy for this tenant (other tests share the
    // database: the tables exist already, the copy is what is checked).
    let copy = include_str!("../migrations/0022_card_titles.sql")
        .split(';')
        .find(|s| s.trim_start().starts_with("INSERT"))
        .unwrap()
        .trim();
    sqlx::query(&db.sql(&format!("{copy} AND a.tenant=?")))
        .bind(t)
        .execute(&db.pool)
        .await?;
    let copied = |chat: i64| {
        let (db, t) = (db.clone(), t.clone());
        async move {
            let rows: Vec<(String, String, String)> = sqlx::query_as(&db.sql(
                "SELECT style,kind,body FROM card_group_assets WHERE tenant=? AND chat_id=? ORDER BY style",
            ))
            .bind(&t)
            .bind(chat)
            .fetch_all(&db.pool)
            .await?;
            anyhow::Ok(rows)
        }
    };
    let expected = vec![
        (
            "glass".to_owned(),
            "background".to_owned(),
            "art-glass".to_owned(),
        ),
        (
            "gold_ring".to_owned(),
            "overlay".to_owned(),
            "art-blackgold".to_owned(),
        ),
    ];
    assert_eq!(copied(CHAT).await?, expected);
    assert_eq!(copied(OTHER).await?, expected);
    assert!(copied(LEFT).await?.is_empty());
    assert!(copied(PLAIN).await?.is_empty());
    let count = |table: &'static str| {
        let (db, t) = (db.clone(), t.clone());
        async move {
            let n: i64 = sqlx::query_scalar(
                &db.sql(&format!("SELECT COUNT(*) FROM {table} WHERE tenant=?")),
            )
            .bind(&t)
            .fetch_one(&db.pool)
            .await?;
            anyhow::Ok(n)
        }
    };
    assert_eq!(count("card_titles").await?, 0, "grades are not titles");
    assert_eq!(
        (
            count("card_tiers").await?,
            count("card_members").await?,
            count("card_assets").await?
        ),
        (1, 1, 2),
        "the old tables stay as a backup"
    );
    // Nothing reads them: the graded member has no title and a normal card.
    e.handle(&mention(1, ADMIN, MEMBER), AT).await?;
    assert_eq!(photos(&e).await?[0].1, "Target|-");
    Ok(())
}

#[tokio::test]
async fn artwork_uploads_are_stored_per_group_and_layout_used_for_rendering_and_removable()
-> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    let art_menu = e
        .handle(&callback(1, OWNER, &format!("carda:{CHAT}:glass")), AT)
        .await?;
    let found = callbacks(&art_menu);
    assert!(found.contains(&format!("carda:{CHAT}:glass:bg")));
    // The four layouts, one click away each.
    for style in ["black_gold", "glass", "terminal", "gold_ring"] {
        assert!(found.contains(&format!("carda:{CHAT}:{style}")), "{style}");
    }
    assert!(
        e.handle(&callback(2, OWNER, &format!("carda:{CHAT}:neon")), AT)
            .await
            .is_err()
    );
    // Prompt, then send a document: too small is refused, a real one is stored.
    e.handle(&callback(3, OWNER, &format!("carda:{CHAT}:glass:bg")), AT)
        .await?;
    let small = image::RgbaImage::new(10, 10);
    let mut small_png = std::io::Cursor::new(Vec::new());
    small.write_to(&mut small_png, image::ImageFormat::Png)?;
    *api.file.lock().unwrap() = Some(small_png.into_inner());
    let upload = |id: i64| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"first_name":"A"},"document":{"file_id":"art","file_name":"bg.png"}}})).unwrap()
    };
    assert!(e.handle(&upload(4), AT).await.is_err());
    assert!(
        cards::art(&e.db, &scope, "glass")
            .await?
            .background
            .is_none()
    );
    let big = image::RgbaImage::from_pixel(1280, 650, image::Rgba([9, 9, 9, 255]));
    let mut big_png = std::io::Cursor::new(Vec::new());
    big.write_to(&mut big_png, image::ImageFormat::Png)?;
    *api.file.lock().unwrap() = Some(big_png.into_inner());
    e.handle(&callback(5, OWNER, &format!("carda:{CHAT}:glass:bg")), AT)
        .await?;
    e.handle(&upload(6), AT).await?;
    // Stored cut to the layout's canvas, as JPEG.
    let stored = cards::art(&e.db, &scope, "glass")
        .await?
        .background
        .unwrap();
    assert_eq!(&stored[..2], [0xFF, 0xD8]);
    assert_eq!(
        image::load_from_memory(&stored)?.to_rgb8().dimensions(),
        (1280, 650)
    );
    assert!(
        cards::art(&e.db, &scope, "terminal")
            .await?
            .background
            .is_none()
    );
    // Rendering with the stored art keeps its pixels (no built-in background).
    e.handle(&callback(7, OWNER, &format!("cardp:{CHAT}:n")), AT)
        .await?;
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE '%cardpreview%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let v: Value = serde_json::from_str(&body)?;
    let jpeg = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        v["body"]["_upload"]["base64"].as_str().unwrap(),
    )?;
    let img = image::load_from_memory(&jpeg)?.to_rgba8();
    // Cards are sent as JPEG: the uploaded flat colour comes back within a
    // small tolerance.
    let pixel = img.get_pixel(5, 5).0;
    assert!(pixel[..3].iter().all(|c| c.abs_diff(9) <= 3), "{pixel:?}");
    // Remove it: the menu shows it off again.
    e.handle(&callback(8, OWNER, &format!("carda:{CHAT}:glass:rmbg")), AT)
        .await?;
    assert!(
        cards::art(&e.db, &scope, "glass")
            .await?
            .background
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn the_built_in_gallery_lists_every_background_and_a_pick_applies_to_the_group() -> Result<()>
{
    // 內建底圖庫 (10-19): black-gold's art page offers the gallery; the page
    // numbers the default and every preset, sends one picture of them all,
    // and a pick stores that preset's bytes for the group (an upload's
    // place), 1 restoring the default.
    let (e, _) = setup().await?;
    simplified(&e).await?;
    let scope = e.scope(CHAT);
    let presets = card::presets(Style::BlackGold);
    assert_eq!(presets.len(), 6);
    let art_menu = e
        .handle(&callback(1, OWNER, &format!("carda:{CHAT}:black_gold")), AT)
        .await?;
    assert!(callbacks(&art_menu).contains(&format!("carda:{CHAT}:black_gold:lib")));
    let (text, _) = page_of(&art_menu);
    assert!(text.contains("内建预设（原图）"), "{text}");
    // Glass has no presets yet: no gallery button there.
    let glass = e
        .handle(&callback(2, OWNER, &format!("carda:{CHAT}:glass")), AT)
        .await?;
    assert!(!callbacks(&glass).contains(&format!("carda:{CHAT}:glass:lib")));
    // The page: seven numbered choices, the default ticked, the sheet queued.
    let page = e
        .handle(
            &callback(3, OWNER, &format!("carda:{CHAT}:black_gold:lib")),
            AT,
        )
        .await?;
    let (text, buttons) = page_of(&page);
    assert!(
        text.contains("1 内建预设（原图） ✅") && text.contains("7 酒红丝绸"),
        "{text}"
    );
    for i in 0..7 {
        assert!(
            buttons.contains(&format!("carda:{CHAT}:black_gold:use:{i}")),
            "{buttons}"
        );
    }
    let sheets: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE '%cardgallery%' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(sheets.len(), 1);
    let sheet: Value = serde_json::from_str(&sheets[0])?;
    assert_eq!(sheet["method"], "sendPhoto");
    assert_eq!(sheet["body"]["chat_id"], OWNER);
    let jpeg = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        sheet["body"]["_upload"]["base64"].as_str().unwrap(),
    )?;
    let (w, h) = image::load_from_memory(&jpeg)?.to_rgb8().dimensions();
    assert!((w, h) == (1272, 1580), "{w}x{h}");
    // Pick 2 (the first preset): stored as its own bytes, marked current;
    // no second sheet.
    let picked = e
        .handle(
            &callback(4, OWNER, &format!("carda:{CHAT}:black_gold:use:1")),
            AT + 1,
        )
        .await?;
    let (text, buttons) = page_of(&picked);
    assert!(
        text.contains("已套用「黑曜石大理石」") && text.contains("2 黑曜石大理石 ✅"),
        "{text}"
    );
    assert!(buttons.contains("✅ 2 黑曜石大理石"), "{buttons}");
    assert_eq!(
        cards::art(&e.db, &scope, "black_gold")
            .await?
            .background
            .as_deref(),
        Some(presets[0].bytes)
    );
    let count: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE '%cardgallery%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(count, 1);
    // The art page names the pick; a VIP preview draws on it.
    let (text, _) = page_of(
        &e.handle(
            &callback(5, OWNER, &format!("carda:{CHAT}:black_gold")),
            AT + 2,
        )
        .await?,
    );
    assert!(text.contains("底图来源：黑曜石大理石"), "{text}");
    // 1 restores the default: nothing stored.
    e.handle(
        &callback(6, OWNER, &format!("carda:{CHAT}:black_gold:use:0")),
        AT + 3,
    )
    .await?;
    assert!(
        cards::art(&e.db, &scope, "black_gold")
            .await?
            .background
            .is_none()
    );
    // Out of range, or a preset of another layout, is refused.
    assert!(
        e.handle(
            &callback(7, OWNER, &format!("carda:{CHAT}:black_gold:use:7")),
            AT + 4
        )
        .await
        .is_err()
    );
    assert!(
        e.handle(
            &callback(8, OWNER, &format!("carda:{CHAT}:glass:use:1")),
            AT + 5
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn only_the_callers_list_and_whoever_operates_the_bot_call_cards_up() -> Result<()> {
    // 1.1 (09-30): 名片呼叫名單 decides; with nobody listed, only whoever
    // operates the bot (10-10; the group's creator alone before).
    let (e, api) = setup().await?;
    let stored = |e: &Engine| {
        let scope = e.scope(CHAT);
        let db = e.db.clone();
        async move {
            let card: CardSettings = db.settings(&scope, "card").await?;
            anyhow::Ok(card)
        }
    };
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            everyone_calls: false,
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    // Nobody listed: a member gets no card, nor does an administrator the
    // owners gave nothing; whoever operates the bot does.
    e.handle(&mention(2, MEMBER, 500), AT).await?;
    assert!(photos(&e).await?.is_empty());
    api.members.lock().unwrap().insert(
        (CHAT, 46),
        json!({"status":"administrator","can_delete_messages":true,"user":{"id":46}}),
    );
    e.handle(&mention(20, 46, 500), AT).await?;
    assert!(photos(&e).await?.is_empty());
    e.handle(&mention(3, OWNER, 504), AT).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    // The list page, from the card's main page, then an id and an @username
    // (seen before) typed in.
    let main = e
        .handle(&callback(4, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    assert!(callbacks(&main).contains(&format!("cardu:{CHAT}")));
    let page = e
        .handle(&callback(5, OWNER, &format!("cardu:{CHAT}")), AT)
        .await?;
    let (text, _) = page_of(&page);
    assert!(text.contains("只有能操作機器人的人能叫"), "{text}");
    assert!(callbacks(&page).contains(&format!("cardu:{CHAT}:add")));
    e.handle(&callback(6, OWNER, &format!("cardu:{CHAT}:add")), AT)
        .await?;
    // Unknown names are named back and nothing is added.
    let hint = e.handle(&private(7, OWNER, "@nobody_here 43"), AT).await?;
    assert!(
        hint.iter()
            .any(|x| x.body.to_string().contains("nobody_here"))
    );
    assert!(stored(&e).await?.trigger_users.is_empty());
    save(
        &e,
        json!({"id":43,"is_bot":false,"first_name":"Bea","username":"bea_w"}),
    )
    .await?;
    e.handle(&private(8, OWNER, &format!("{MEMBER}\n@bea_w")), AT)
        .await?;
    assert_eq!(stored(&e).await?.trigger_users, vec![MEMBER, 43]);
    // A listed member's mention makes a card; that of an administrator the
    // owners gave nothing does not; whoever operates the bot still calls
    // cards up, on the callers list or not.
    e.handle(&mention(9, MEMBER, 501), AT).await?;
    assert_eq!(photos(&e).await?.len(), 2);
    e.handle(&mention(10, 46, 502), AT).await?;
    assert_eq!(photos(&e).await?.len(), 2);
    e.handle(&mention(11, OWNER, 505), AT).await?;
    assert_eq!(photos(&e).await?.len(), 3);
    // Removed from the list: no more cards from them.
    e.handle(
        &callback(12, OWNER, &format!("cardu:{CHAT}:rm:{MEMBER}")),
        AT,
    )
    .await?;
    assert_eq!(stored(&e).await?.trigger_users, vec![43]);
    e.handle(&mention(13, MEMBER, 503), AT).await?;
    assert_eq!(photos(&e).await?.len(), 3);
    // The more page no longer offers the old choice; it opens the artwork.
    let more = e
        .handle(&callback(14, OWNER, &format!("m:{CHAT}:card:more")), AT)
        .await?;
    let found = callbacks(&more);
    assert!(
        !found.iter().any(|c| c.contains(":card:trigger")),
        "{found:?}"
    );
    assert!(found.contains(&format!("carda:{CHAT}:black_gold")));
    Ok(())
}

/// Card photo jobs, sent or not: (chat, the deletion delay attached, if any).
async fn card_jobs(e: &Engine) -> Result<Vec<(i64, Option<i64>)>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|b| serde_json::from_str::<Value>(&b).ok())
        .filter(|v| v["method"] == "sendPhoto")
        .map(|v| {
            (
                v["body"]["chat_id"].as_i64().unwrap(),
                v["body"]["_after_send"]["delete_after"].as_i64(),
            )
        })
        .collect())
}

#[tokio::test]
async fn group_cards_can_go_after_a_set_time_while_previews_stay() -> Result<()> {
    // 09-27: the owner's cards in the group, deleted after 1, 5 or 10 minutes
    // or a typed time; its own setting, kept by default.
    let (e, _) = setup().await?;
    let (text, buttons) = page_of(
        &e.handle(&callback(1, OWNER, &format!("m:{CHAT}:card")), AT)
            .await?,
    );
    assert!(
        text.contains("自動刪除： 否") || text.contains("自动删除： 否"),
        "{text}"
    );
    for value in [60, 300, 600, 0] {
        let preset = format!("p:{CHAT}:card:delete_after:{value}");
        assert!(buttons.contains(&preset), "{preset}");
    }
    assert!(buttons.contains(&format!("f:{CHAT}:card:delete_after")));
    // Kept by default.
    e.handle(&mention(2, ADMIN, MEMBER), AT).await?;
    assert_eq!(card_jobs(&e).await?, vec![(CHAT, None)]);
    // Five minutes: the next card goes 300 seconds after it lands.
    e.handle(
        &callback(3, OWNER, &format!("p:{CHAT}:card:delete_after:300")),
        AT,
    )
    .await?;
    e.handle(&mention(4, ADMIN, MEMBER), AT + 60).await?;
    assert_eq!(card_jobs(&e).await?[1], (CHAT, Some(300)));
    while let Some(job) = e.db.claim_job(&e.tenant, AT + 60).await? {
        execute_job_at(&e, &job, AT + 60).await?;
    }
    let deletions: Vec<(String, i64)> = sqlx::query_as(
        &e.db
            .sql("SELECT body,due_at FROM jobs WHERE tenant=? AND body LIKE '%deleteMessages%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(deletions.len(), 1, "{deletions:?}");
    assert_eq!(deletions[0].1, AT + 60 + 300);
    assert!(deletions[0].0.contains("\"message_ids\":[500]"));
    // A typed time, to the second, shows ticked on the page.
    let (asked, _) = page_of(
        &e.handle(
            &callback(5, OWNER, &format!("f:{CHAT}:card:delete_after")),
            AT,
        )
        .await?,
    );
    assert!(asked.contains("1分30秒"), "{asked}");
    let (text, buttons) = page_of(&e.handle(&private(6, OWNER, "1分30秒"), AT).await?);
    let stored: CardSettings = e.db.settings(&e.scope(CHAT), "card").await?;
    assert_eq!(stored.delete_after, 90);
    assert!(text.contains("1 分 30 秒"), "{text}");
    assert!(buttons.contains("1 分 30 秒"), "{buttons}");
    // A private preview is never deleted.
    e.handle(&callback(7, OWNER, &format!("cardp:{CHAT}:v")), AT)
        .await?;
    let jobs = card_jobs(&e).await?;
    let preview = jobs
        .iter()
        .find(|(chat, _)| *chat == OWNER)
        .expect("preview");
    assert_eq!(preview.1, None);
    Ok(())
}

#[tokio::test]
async fn card_menus_carry_the_premium_emoji() -> Result<()> {
    // 09-27: the titles list and the trigger list use the animated emoji.
    let (e, _) = setup().await?;
    for (id, data, button) in [
        (1, format!("cardn:{CHAT}:0"), format!("cardn:{CHAT}:set")),
        (2, format!("cardu:{CHAT}"), format!("cardu:{CHAT}:add")),
    ] {
        let (text, buttons) = page_of(&e.handle(&callback(id, OWNER, &data), AT).await?);
        assert!(text.starts_with("<tg-emoji"), "{data}: {text}");
        let icon = format!("\"callback_data\":\"{button}\",\"icon_custom_emoji_id\"");
        assert!(buttons.contains(&icon), "{data}: {buttons}");
    }
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R34, R45, F472) --------------------------------

#[tokio::test]
async fn a_mention_with_a_premium_emoji_makes_a_card() -> Result<()> {
    let (e, _) = setup().await?;
    // 「@someone 🎉」 with a member emoji: the emoji is decoration.
    let update: Update = serde_json::from_value(json!({"update_id":1,"message":{"message_id":1,
        "date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"甲群"},"from":{"id":ADMIN,"first_name":"A"},
        "text":"X 🎉","entities":[
            {"type":"text_mention","offset":0,"length":1,"user":{"id":MEMBER,"first_name":"Target"}},
            {"type":"custom_emoji","offset":2,"length":2,"custom_emoji_id":"5368324170671202286"}]}}))?;
    e.handle(&update, AT).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    // A second real entity (a link) still makes none.
    let update: Update = serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,
        "date":AT+60,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"A"},
        "text":"X https://a.test","entities":[
            {"type":"text_mention","offset":0,"length":1,"user":{"id":MEMBER,"first_name":"Target"}},
            {"type":"url","offset":2,"length":14}]}}))?;
    e.handle(&update, AT + 60).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_mention_the_link_lockdown_removed_makes_no_card() -> Result<()> {
    let (e, _) = setup().await?;
    // @username counts as a link here: the message goes at once, and no
    // card answers a message already gone.
    e.db.put_settings(
        &e.scope(CHAT),
        "linkblock",
        &json!({"enabled":true,"mentions":true}),
    )
    .await?;
    save(
        &e,
        json!({"id":MEMBER,"is_bot":false,"first_name":"Target","username":"target_user"}),
    )
    .await?;
    // A member who calls cards: the lockdown passes administrators by, as
    // every member rule does (10-10).
    const CALLER: i64 = 47;
    e.db.edit_settings(&e.scope(CHAT), "card", |mut card| {
        card["trigger_users"] = json!([CALLER]);
        Ok(card)
    })
    .await?;
    e.handle(&at_username(1, CALLER, "target_user"), AT).await?;
    assert!(photos(&e).await?.is_empty());
    let deleted: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND body LIKE '%deleteMessages%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(deleted.len(), 1);
    // Without the lockdown, the same mention makes one.
    e.db.put_settings(&e.scope(CHAT), "linkblock", &json!({}))
        .await?;
    e.handle(&at_username(2, CALLER, "target_user"), AT + 60)
        .await?;
    assert_eq!(photos(&e).await?.len(), 1);
    Ok(())
}

// ---- 1.1 (09-30 使用者核對): 呼叫名單, 尊贵名單, 设为普通 ----------------------

#[tokio::test]
async fn the_vip_list_decides_the_card_and_members_off_it_are_regular() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    // On the list without a title: the VIP layout, no title.
    assert!(cards::set_premium(&e.db, &scope, MEMBER, OWNER, AT).await?);
    assert!(!cards::set_premium(&e.db, &scope, MEMBER, OWNER, AT).await?);
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("")
    );
    e.handle(&mention(1, ADMIN, MEMBER), AT).await?;
    // Off it: everyone mentioned is regular.
    e.handle(&mention(2, ADMIN, 43), AT).await?;
    let cards = photos(&e).await?;
    assert_eq!(
        cards
            .iter()
            .map(|c| (c.1.as_str(), c.2.as_str()))
            .collect::<Vec<_>>(),
        [("Target|", "black_gold"), ("Target|-", "glass")]
    );
    // A title, then cleared: still VIP; 设为普通 takes them off.
    cards::set_title(&e.db, &scope, MEMBER, "店长", OWNER, AT).await?;
    assert_eq!(
        cards::clear_title(&e.db, &scope, MEMBER, OWNER, AT + 1)
            .await?
            .as_deref(),
        Some("店长")
    );
    assert_eq!(
        cards::title(&e.db, &scope, MEMBER).await?.as_deref(),
        Some("")
    );
    assert_eq!(
        cards::remove_premium(&e.db, &scope, MEMBER, None)
            .await?
            .as_deref(),
        Some("")
    );
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn setting_regular_takes_typed_members_off_the_vip_list() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    simplified(&e).await?;
    save(
        &e,
        json!({"id":43,"is_bot":false,"first_name":"Bea","username":"bea_w"}),
    )
    .await?;
    cards::set_title(&e.db, &scope, 43, "工程师", OWNER, AT).await?;
    cards::set_premium(&e.db, &scope, MEMBER, OWNER, AT).await?;
    let prompt = e
        .handle(&callback(1, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    let (text, _) = page_of(&prompt);
    assert!(
        text.contains("设为普通") && text.contains("头衔一并清除"),
        "{text}"
    );
    let result = e
        .handle(
            &private(
                2,
                OWNER,
                &format!("@bea_w\n{MEMBER}\n44\n@nobody_here\n@ab 多余"),
            ),
            AT + 1,
        )
        .await?;
    let (text, buttons) = page_of(&result);
    // Two off the 尊贵 list, and 44, who was regular all along, now on the
    // 普通 one (09-30).
    assert!(
        text.contains("已设为普通 3 人、头衔变更 0 笔、失败 2 行"),
        "{text}"
    );
    assert_eq!(text.matches("已设为普通（移出尊贵）").count(), 2, "{text}");
    assert!(
        text.lines()
            .any(|l| l.contains("第 4 行") && l.contains("找不到这个用户名")),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|l| l.contains("第 5 行") && l.contains("格式不对")),
        "{text}"
    );
    assert!(buttons.contains(&format!("cardn:{CHAT}:0")));
    assert!(buttons.contains(&format!("cardn:{CHAT}:reg:0")));
    assert!(cards::title(&e.db, &scope, 43).await?.is_none());
    assert!(cards::title(&e.db, &scope, MEMBER).await?.is_none());
    assert_eq!(audits(&e, "card_premium_removed").await?.len(), 2);
    Ok(())
}

/// 10-03 業主「普通用戶這個類別也要可以自定義頭銜」: a 设为普通 line may
/// carry a title; the capsule reads it (the regular layout, no tick), the
/// list shows it, `-` clears it, and it goes when the member leaves the list.
#[tokio::test]
async fn a_regular_member_can_have_a_title_of_their_own() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    simplified(&e).await?;
    e.db.put_settings(
        &scope,
        "card",
        &json!({"enabled":true,"trigger_users":[ADMIN],"cooldown":0}),
    )
    .await?;
    let titles = |e: &Engine| {
        let scope = e.scope(CHAT);
        let db = e.db.clone();
        async move {
            let card: CardSettings = db.settings(&scope, "card").await?;
            anyhow::Ok(card.regular_titles)
        }
    };
    // The prompt says how; one line with a title, one without.
    let (text, _) = page_of(
        &e.handle(&callback(1, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
            .await?,
    );
    assert!(text.contains("@用户名 头衔"), "{text}");
    let (text, _) = page_of(
        &e.handle(&private(2, OWNER, &format!("{MEMBER} 学徒\n44")), AT + 1)
            .await?,
    );
    assert!(
        text.contains("已设为普通 2 人、头衔变更 1 笔、失败 0 行") && text.contains("头衔：学徒"),
        "{text}"
    );
    assert_eq!(
        titles(&e).await?.into_iter().collect::<Vec<_>>(),
        [(MEMBER, "学徒".to_owned())]
    );
    // The list shows it on the member's button (10-19: the text no longer
    // lists members).
    let (text, buttons) = page_of(
        &e.handle(&callback(3, OWNER, &format!("cardn:{CHAT}:reg:0")), AT)
            .await?,
    );
    assert!(!text.contains("<code>"), "{text}");
    assert!(buttons.contains("· 学徒 · 🗑"), "{buttons}");
    assert!(buttons.contains("设为普通／头衔"), "{buttons}");
    // Their card: the regular layout, the title on the capsule.
    e.handle(&mention(4, ADMIN, MEMBER), AT + 60).await?;
    let cards = queued(&e).await?;
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["style"], "glass");
    assert!(cards[0]["title"].is_null());
    assert_eq!(cards[0]["details"]["regular_title"], "学徒");
    // A title too long is refused; `-` clears it, and they stay regular.
    e.handle(&callback(5, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    let (text, _) = page_of(
        &e.handle(
            &private(6, OWNER, &format!("{MEMBER} {}", "长".repeat(21))),
            AT + 2,
        )
        .await?,
    );
    assert!(text.contains("失败 1 行"), "{text}");
    e.handle(&callback(7, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    let (text, _) = page_of(
        &e.handle(&private(8, OWNER, &format!("{MEMBER} -")), AT + 3)
            .await?,
    );
    assert!(
        text.contains("已设为普通 0 人、头衔变更 1 笔") && text.contains("头衔已清除"),
        "{text}"
    );
    assert!(titles(&e).await?.is_empty());
    let card: CardSettings = e.db.settings(&scope, "card").await?;
    assert!(card.regular_users.contains(&MEMBER));
    // Leaving the list (🗑, or 设为尊贵) leaves the title behind.
    cards::edit_regular_titles(
        &e.db,
        &scope,
        &[(MEMBER, "学徒".into()), (44, "帮手".into())],
    )
    .await?;
    e.handle(
        &callback(9, OWNER, &format!("cardn:{CHAT}:regrm:{MEMBER}:0")),
        AT,
    )
    .await?;
    e.handle(&callback(10, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    e.handle(&private(11, OWNER, "44 店长"), AT + 4).await?;
    assert!(titles(&e).await?.is_empty());
    // Whom the list does not hold gets no title.
    cards::edit_regular_titles(&e.db, &scope, &[(MEMBER, "学徒".into())]).await?;
    assert!(titles(&e).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_regular_list_shows_who_was_set_and_leaves_one_list_for_the_other() -> Result<()> {
    // 09-30, the 业主: 「尊贵用户可以添加，普通用户添加了不显示有谁」.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    simplified(&e).await?;
    save(
        &e,
        json!({"id":43,"is_bot":false,"first_name":"Bea","username":"bea_w"}),
    )
    .await?;
    cards::set_title(&e.db, &scope, 43, "工程师", OWNER, AT).await?;
    let regulars = |e: &Engine| {
        let scope = e.scope(CHAT);
        let db = e.db.clone();
        async move {
            let card: cards::CardSettings = db.settings(&scope, "card").await?;
            anyhow::Ok(card.regular_users)
        }
    };
    // Empty at first; the page says so and offers 设为普通.
    let page = e
        .handle(&callback(1, OWNER, &format!("cardn:{CHAT}:reg:0")), AT)
        .await?;
    let (text, buttons) = page_of(&page);
    assert!(
        text.contains("普通用户: 0") && text.contains("还没有"),
        "{text}"
    );
    assert!(
        buttons.contains(&format!("cardn:{CHAT}:regadd")),
        "{buttons}"
    );
    // The 1.1 button opens the list too.
    let (text, _) = page_of(
        &e.handle(&callback(2, OWNER, &format!("cardn:{CHAT}:normal")), AT)
            .await?,
    );
    assert!(text.contains("普通用户: 0"), "{text}");
    // Setting two regular: the list shows them, newest first.
    e.handle(&callback(3, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    e.handle(&private(4, OWNER, "@bea_w\n44"), AT + 1).await?;
    assert_eq!(regulars(&e).await?, vec![43, 44]);
    let (text, buttons) = page_of(
        &e.handle(&callback(5, OWNER, &format!("cardn:{CHAT}:reg:0")), AT)
            .await?,
    );
    assert!(text.contains("普通用户: 2"), "{text}");
    // Newest first, as buttons (10-19): 44 was added after 43 (Bea).
    assert!(!text.contains("<code>"), "{text}");
    assert!(
        buttons.find(&format!("cardn:{CHAT}:regrm:44:0")).unwrap()
            < buttons.find(&format!("cardn:{CHAT}:regrm:43:0")).unwrap(),
        "{buttons}"
    );
    assert!(
        buttons.contains(&format!("cardn:{CHAT}:regrm:44:0")),
        "{buttons}"
    );
    // Again: already there.
    e.handle(&callback(6, OWNER, &format!("cardn:{CHAT}:regadd")), AT)
        .await?;
    let (text, _) = page_of(&e.handle(&private(7, OWNER, "44"), AT + 2).await?);
    assert!(
        text.contains("已设为普通 0 人") && text.contains("本来就在普通名单"),
        "{text}"
    );
    // 设为尊贵 takes Bea off the 普通 list.
    e.handle(&callback(8, OWNER, &format!("cardn:{CHAT}:set")), AT)
        .await?;
    e.handle(&private(9, OWNER, "@bea_w 店长"), AT + 3).await?;
    assert_eq!(regulars(&e).await?, vec![44]);
    assert_eq!(
        cards::title(&e.db, &scope, 43).await?.as_deref(),
        Some("店长")
    );
    // The 尊贵 list's 🗑, confirmed, puts her back on it.
    let revision: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT updated_at FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=43"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    e.handle(
        &callback(10, OWNER, &format!("cardn:{CHAT}:rmy:43:{revision}:0")),
        AT,
    )
    .await?;
    assert!(cards::title(&e.db, &scope, 43).await?.is_none());
    assert_eq!(regulars(&e).await?, vec![44, 43]);
    // 🗑 on the 普通 list takes one off; a second click only says so.
    e.handle(
        &callback(11, OWNER, &format!("cardn:{CHAT}:regrm:44:0")),
        AT,
    )
    .await?;
    assert_eq!(regulars(&e).await?, vec![43]);
    let (text, _) = page_of(
        &e.handle(
            &callback(12, OWNER, &format!("cardn:{CHAT}:regrm:44:0")),
            AT,
        )
        .await?,
    );
    assert!(text.contains("已经不在普通名单"), "{text}");
    // The card page counts them.
    let (text, buttons) = page_of(
        &e.handle(&callback(13, OWNER, &format!("m:{CHAT}:card")), AT)
            .await?,
    );
    assert!(text.contains("普通用户： 1 人"), "{text}");
    assert!(
        buttons.contains(&format!("cardn:{CHAT}:reg:0")),
        "{buttons}"
    );
    // Only whoever may operate the bot changes it.
    for data in [
        format!("cardn:{CHAT}:regadd"),
        format!("cardn:{CHAT}:regrm:43:0"),
    ] {
        assert!(
            e.handle(&callback(14, MEMBER, &data), AT).await.is_err(),
            "{data}"
        );
    }
    assert_eq!(regulars(&e).await?, vec![43]);
    // An import leaves each group's own list.
    let copied = gouer::bot::groupcmds::imported(
        "card",
        &json!({"regular_users":[1,2],"trigger_users":[3]}),
        Some(&json!({"regular_users":[9]})),
        &Default::default(),
    )?;
    assert_eq!(copied["regular_users"], json!([9]));
    assert_eq!(copied["trigger_users"], json!([]));
    Ok(())
}

#[tokio::test]
async fn the_card_page_shows_the_callers_and_the_vip_list() -> Result<()> {
    let (e, _) = setup().await?;
    simplified(&e).await?;
    cards::set_premium(&e.db, &e.scope(CHAT), MEMBER, OWNER, AT).await?;
    let page = e
        .handle(&callback(1, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    let (text, _) = page_of(&page);
    assert!(text.contains("呼叫名单： 1 人"), "{text}");
    assert!(text.contains("尊贵用户： 1 人"), "{text}");
    assert!(text.contains("普通用户： 0 人"), "{text}");
    let found = callbacks(&page);
    for data in [
        format!("cardu:{CHAT}"),
        format!("cardn:{CHAT}:0"),
        format!("cardn:{CHAT}:reg:0"),
        format!("cardp:{CHAT}:v"),
    ] {
        assert!(found.contains(&data), "{data}: {found:?}");
    }
    assert!(found.iter().all(|c| c.len() <= 64), "{found:?}");
    // With nobody listed, the page says the owner alone calls cards up.
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            everyone_calls: false,
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    let page = e
        .handle(&callback(2, OWNER, &format!("m:{CHAT}:card")), AT)
        .await?;
    let (text, _) = page_of(&page);
    assert!(text.contains("只有能操作机器人的人 @ 人会出名片"), "{text}");
    // In every language, no label falls back to the missing-label mark.
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
            .await?;
        for data in [
            format!("m:{CHAT}:card"),
            format!("m:{CHAT}:card:more"),
            format!("cardn:{CHAT}:0"),
            format!("cardu:{CHAT}"),
        ] {
            let page = e.handle(&callback(3, OWNER, &data), AT).await?;
            let (text, buttons) = page_of(&page);
            assert!(
                !text.contains('…') && !buttons.contains('…'),
                "{language} {data}: {text}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_group_tag_row_shows_telegrams_title_not_the_one_set_here() -> Result<()> {
    // 10-03 (the user: 「要顯示 TG自帶頭銜 不是顯示我們自定義的頭銜」): 群内标记
    // shows what Telegram gives the member; the title set here stays on the
    // capsule only.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    cards::set_title(&e.db, &scope, MEMBER, "店长", OWNER, AT).await?;
    cards::set_title(&e.db, &scope, 43, "老板boss", OWNER, AT).await?;
    // Telegram's own title for 43, as its member record carries it.
    e.lookups.put_member(
        CHAT,
        43,
        json!({"status":"administrator","custom_title":"群主","user":{"id":43}}),
        AT,
    );
    e.handle(&mention(2, ADMIN, MEMBER), AT).await?;
    e.handle(&mention(3, ADMIN, 43), AT).await?;
    let cards: Vec<(Value, Value)> = queued(&e)
        .await?
        .into_iter()
        .map(|card| (card["title"].clone(), card["details"]["tag"].clone()))
        .collect();
    assert_eq!(
        cards,
        [
            (json!("店长"), Value::Null),
            (json!("老板boss"), json!("群主"))
        ]
    );
    Ok(())
}

/// Telegram's notice that an administrator changed a member's tag.
fn retagged(id: i64, user: i64, old: &str, new: &str) -> Update {
    let member = |tag: &str| {
        json!({"status":"restricted","is_member":true,"can_send_messages":true,"tag":tag,
            "user":{"id":user,"first_name":"T"}})
    };
    serde_json::from_value(json!({"update_id":id,"chat_member":{"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
        "from":{"id":OWNER,"first_name":"O"},
        "old_chat_member":member(old),"new_chat_member":member(new)}}))
    .unwrap()
}

#[tokio::test]
async fn the_group_tag_is_asked_of_the_platform_when_it_is_not_known() -> Result<()> {
    // 10-03 二修 (the user: 「沒有掛上TG自帶的頭銜功能」): read from memory
    // alone, the card of a member who had not posted since the bot started
    // read 「-」 for 群内标记 (12 of the 39 cards the Dutch host had sent).
    // Their member record is asked for the card.
    let (e, api) = setup().await?;
    const TAGGED: i64 = 4343;
    let record = |tag: &str| {
        json!({"status":"restricted","is_member":true,"can_send_messages":true,"tag":tag,
            "user":{"id":TAGGED,"first_name":"T"}})
    };
    let tag_of = |card: Option<Value>| card.unwrap()["details"]["tag"].clone();
    api.members
        .lock()
        .unwrap()
        .insert((CHAT, TAGGED), record("草莓熊"));
    // Never seen posting, as after a restart: asked once, and shown.
    e.handle(&mention(1, ADMIN, TAGGED), AT).await?;
    assert_eq!(tag_of(queued(&e).await?.pop()), "草莓熊");
    assert_eq!(api.lookups(TAGGED), 1);
    // The record is kept a while: the next card asks nothing.
    e.handle(&mention(2, ADMIN, TAGGED), AT + 60).await?;
    assert_eq!(tag_of(queued(&e).await?.pop()), "草莓熊");
    assert_eq!(api.lookups(TAGGED), 1);
    // The tag is changed on Telegram: its notice retires the kept record,
    // so the next card shows the new one at once.
    api.members
        .lock()
        .unwrap()
        .insert((CHAT, TAGGED), record("小熊"));
    e.handle(&retagged(3, TAGGED, "草莓熊", "小熊"), AT + 90)
        .await?;
    e.handle(&mention(4, ADMIN, TAGGED), AT + 120).await?;
    assert_eq!(tag_of(queued(&e).await?.pop()), "小熊");
    assert_eq!(api.lookups(TAGGED), 2);
    // The platform gives no answer about them once the kept record has run
    // out: the card still goes out, with the tag their latest message
    // carried.
    e.handle(
        &post(
            5,
            CHAT,
            json!({"id":TAGGED,"first_name":"T"}),
            AT + 150,
            json!({"sender_tag":"熊老板"}),
        ),
        AT + 150,
    )
    .await?;
    api.unreachable.lock().unwrap().push(TAGGED);
    e.handle(&mention(6, ADMIN, TAGGED), AT + 900).await?;
    assert_eq!(tag_of(queued(&e).await?.pop()), "熊老板");
    assert_eq!(api.lookups(TAGGED), 3, "asked, without an answer");
    // No answer and nothing seen: the card goes out without a tag.
    api.unreachable.lock().unwrap().push(5656);
    e.handle(&mention(7, ADMIN, 5656), AT + 960).await?;
    let card = queued(&e).await?.pop().unwrap();
    assert_eq!(
        (&card["user"], &card["details"]["tag"]),
        (&json!(5656), &Value::Null)
    );
    Ok(())
}

#[tokio::test]
async fn only_listed_members_get_a_card_unless_the_group_switches_it_off() -> Result<()> {
    // 09-30, the 业主: 「普通用户和尊贵用户使用一样，都是统一添加才会有」 and
    // 「最好是id绑定」 (the lists hold user ids).
    let (e, _) = setup().await?;
    simplified(&e).await?;
    let scope = e.scope(CHAT);
    // A group that never stored the switch keeps to its lists.
    e.db.put_settings(
        &scope,
        "card",
        &json!({"enabled":true,"trigger_users":[ADMIN],"cooldown":0}),
    )
    .await?;
    let stored: CardSettings = e.db.settings(&scope, "card").await?;
    assert!(stored.listed_only);
    // Nobody added: no card.
    e.handle(&mention(1, ADMIN, MEMBER), AT).await?;
    assert!(photos(&e).await?.is_empty());
    // On the 普通 list, the regular card; on the 尊贵 list, the VIP one.
    cards::edit_regulars(&e.db, &scope, &[MEMBER], &[]).await?;
    e.handle(&mention(2, ADMIN, MEMBER), AT + 60).await?;
    cards::set_title(&e.db, &scope, 43, "店长", OWNER, AT).await?;
    e.handle(&mention(3, ADMIN, 43), AT + 120).await?;
    let found = photos(&e).await?;
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].2, "glass");
    assert_eq!(
        (found[1].1.as_str(), found[1].2.as_str()),
        ("Target|店长", "black_gold")
    );
    // The page says so, and switches it.
    let (text, buttons) = page_of(
        &e.handle(&callback(4, OWNER, &format!("m:{CHAT}:card")), AT)
            .await?,
    );
    assert!(text.contains("没加进名单的人： 不出名片"), "{text}");
    assert!(
        buttons.contains(&format!("s:{CHAT}:card:listed_only:false")),
        "{buttons}"
    );
    let (text, _) = page_of(
        &e.handle(&callback(5, OWNER, &format!("cardn:{CHAT}:reg:0")), AT)
            .await?,
    );
    assert!(text.contains("两份名单都没有的人不出名片"), "{text}");
    e.handle(
        &callback(6, OWNER, &format!("s:{CHAT}:card:listed_only:false")),
        AT,
    )
    .await?;
    let stored: CardSettings = e.db.settings(&scope, "card").await?;
    assert!(!stored.listed_only);
    // Switched off: everyone mentioned gets one again (regular unless 尊贵).
    e.handle(&mention(7, ADMIN, 44), AT + 180).await?;
    let found = photos(&e).await?;
    assert_eq!(found.len(), 3, "{found:?}");
    assert_eq!(found[2].2, "glass");
    Ok(())
}

#[tokio::test]
async fn every_member_calls_cards_up_unless_switched_off() -> Result<()> {
    // 10-01 (the 業主: 「需要普通用户也能艾特识别」): on for every group,
    // the ones from before too; off, the list decides again.
    let (e, _) = setup().await?;
    let stored: CardSettings = serde_json::from_value(json!({"enabled":true,"listed_only":false}))?;
    assert!(stored.everyone_calls);
    e.db.put_settings(&e.scope(CHAT), "card", &stored).await?;
    e.handle(&mention(1, MEMBER, ADMIN), AT).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    e.handle(
        &callback(2, OWNER, &format!("s:{CHAT}:card:everyone_calls:false")),
        AT + 60,
    )
    .await?;
    let stored: CardSettings = e.db.settings(&e.scope(CHAT), "card").await?;
    assert!(!stored.everyone_calls);
    e.handle(&mention(3, MEMBER, ADMIN), AT + 120).await?;
    assert_eq!(photos(&e).await?.len(), 1);
    Ok(())
}

/// A 1280×650 picture of one colour (a background every layout accepts).
fn picture(shade: u8) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(1280, 650, image::Rgba([shade, 90, 255 - shade, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
/// A picture sent as a file in `from`'s private chat.
fn document(id: i64, from: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"A"},"document":{"file_id":"art","file_name":"bg.png"}}})).unwrap()
}
/// The text of what a click or message showed.
fn shown(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
/// The latest gallery overview queued for `chat`'s gallery page.
async fn overview(e: &Engine, chat: i64) -> Result<image::RgbaImage> {
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY due_at DESC LIMIT 1"),
    )
    .bind(&e.tenant)
    .bind(format!("%:cardgallery:{chat}:%"))
    .fetch_one(&e.db.pool)
    .await?;
    let v: Value = serde_json::from_str(&body)?;
    let jpeg = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        v["body"]["_upload"]["base64"].as_str().unwrap(),
    )?;
    Ok(image::load_from_memory(&jpeg)?.to_rgba8())
}

#[tokio::test]
async fn an_uploaded_background_joins_the_gallery_every_group_picks_from() -> Result<()> {
    // 1.1 補六十 (10-27): a background uploaded for one group shows in its
    // layout's gallery for every group of the bot (the user: 所有群共用);
    // a pick copies it, its uploader or the bot's owners may delete it, and
    // groups using it keep it.
    let (e, api) = setup().await?;
    *api.file.lock().unwrap() = Some(picture(40));
    e.handle(
        &callback(1, ADMIN, &format!("carda:{CHAT}:black_gold:bg")),
        AT,
    )
    .await?;
    let menu = e.handle(&document(2, ADMIN), AT + 60).await?;
    let stored = cards::art(&e.db, &e.scope(CHAT), "black_gold")
        .await?
        .background
        .unwrap();
    let uploads = cards::gallery_uploads(&e.db, &e.tenant, "black_gold").await?;
    assert_eq!(uploads.len(), 1);
    let id = uploads[0].id.clone();
    assert_eq!(id, cards::upload_id(&stored));
    assert_eq!(
        (
            uploads[0].uploaded_by,
            uploads[0].source_chat,
            uploads[0].created_at
        ),
        (ADMIN, CHAT, AT + 60)
    );
    assert_eq!(
        cards::gallery_upload(&e.db, &e.tenant, "black_gold", &id).await?,
        Some(stored.clone())
    );
    // The art menu names where the background comes from: the upload, when
    // (Taipei time), and the gallery now has one more.
    let text = shown(&menu);
    assert!(text.contains("自訂 01-15 16:01"), "{text}");
    assert!(callbacks(&menu).contains(&format!("carda:{CHAT}:black_gold:lib")));
    assert_eq!(audits(&e, "card_asset").await?[0]["gallery"], json!(id));

    // The other group's gallery lists it eighth (the default, six presets,
    // then the uploads), by id; its administrator may pick it, not delete it.
    let fixed = card::presets(Style::BlackGold).len() + 1;
    let gallery = e
        .handle(
            &callback(3, OTHER_ADMIN, &format!("carda:{OTHER}:black_gold:lib")),
            AT + 120,
        )
        .await?;
    let text = shown(&gallery);
    assert!(
        text.contains(&format!("{} 自訂 01-15 16:01", fixed + 1)),
        "{text}"
    );
    let buttons = callbacks(&gallery);
    assert!(buttons.contains(&format!("carda:{OTHER}:black_gold:mine:{id}")));
    assert!(!buttons.contains(&format!("carda:{OTHER}:black_gold:mines")));
    // The overview picture has it too: the eighth tile, second column of
    // the fourth row, in the upload's colour.
    let sheet = overview(&e, OTHER).await?;
    let (thumb_h, row) = ((600.0f32 * 650.0 / 1280.0).round() as u32, 3);
    let pixel = sheet
        .get_pixel(24 + 624 + 300, 24 + row * (thumb_h + 60 + 24) + thumb_h / 2)
        .0;
    assert!(
        pixel[0].abs_diff(40) < 12 && pixel[2].abs_diff(215) < 12,
        "{pixel:?}"
    );
    let picked = e
        .handle(
            &callback(
                4,
                OTHER_ADMIN,
                &format!("carda:{OTHER}:black_gold:mine:{id}"),
            ),
            AT + 180,
        )
        .await?;
    assert_eq!(
        cards::art(&e.db, &e.scope(OTHER), "black_gold")
            .await?
            .background,
        Some(stored.clone())
    );
    assert!(
        shown(&picked).contains(&format!("{} 自訂 01-15 16:01 ✅", fixed + 1)),
        "{}",
        shown(&picked)
    );
    assert_eq!(
        audits(&e, "card_art_preset").await?,
        vec![json!({"style":"black_gold","preset":format!("upload:{id}")})]
    );
    // Not theirs to delete.
    assert!(
        e.handle(
            &callback(
                5,
                OTHER_ADMIN,
                &format!("carda:{OTHER}:black_gold:rmmine:{id}")
            ),
            AT
        )
        .await
        .is_err()
    );
    assert_eq!(
        cards::gallery_uploads(&e.db, &e.tenant, "black_gold")
            .await?
            .len(),
        1
    );

    // Its uploader deletes it from the delete page: gone from the gallery,
    // and the group using it keeps it (as an upload the gallery lacks).
    let page = e
        .handle(
            &callback(6, ADMIN, &format!("carda:{CHAT}:black_gold:mines")),
            AT,
        )
        .await?;
    assert!(callbacks(&page).contains(&format!("carda:{CHAT}:black_gold:rmmine:{id}")));
    let after = e
        .handle(
            &callback(7, ADMIN, &format!("carda:{CHAT}:black_gold:rmmine:{id}")),
            AT,
        )
        .await?;
    assert!(
        shown(&after).contains("已從底圖庫刪除"),
        "{}",
        shown(&after)
    );
    assert!(
        cards::gallery_uploads(&e.db, &e.tenant, "black_gold")
            .await?
            .is_empty()
    );
    assert_eq!(
        cards::art(&e.db, &e.scope(OTHER), "black_gold")
            .await?
            .background,
        Some(stored.clone())
    );
    assert_eq!(
        audits(&e, "card_gallery_removed").await?,
        vec![json!({"style":"black_gold","id":id,"uploaded_by":ADMIN})]
    );
    assert!(
        e.handle(
            &callback(
                8,
                OTHER_ADMIN,
                &format!("carda:{OTHER}:black_gold:mine:{id}")
            ),
            AT
        )
        .await
        .is_err()
    );
    let menu = e
        .handle(
            &callback(9, OTHER_ADMIN, &format!("carda:{OTHER}:black_gold")),
            AT,
        )
        .await?;
    assert!(shown(&menu).contains("自訂上傳"), "{}", shown(&menu));

    // The bot's owner may delete anyone's upload.
    *api.file.lock().unwrap() = Some(picture(120));
    e.handle(
        &callback(10, ADMIN, &format!("carda:{CHAT}:black_gold:bg")),
        AT,
    )
    .await?;
    e.handle(&document(11, ADMIN), AT + 240).await?;
    let id = cards::gallery_uploads(&e.db, &e.tenant, "black_gold").await?[0]
        .id
        .clone();
    let page = e
        .handle(
            &callback(12, BOSS, &format!("carda:{CHAT}:black_gold:mines")),
            AT,
        )
        .await?;
    assert!(callbacks(&page).contains(&format!("carda:{CHAT}:black_gold:rmmine:{id}")));
    e.handle(
        &callback(13, BOSS, &format!("carda:{CHAT}:black_gold:rmmine:{id}")),
        AT,
    )
    .await?;
    assert!(
        cards::gallery_uploads(&e.db, &e.tenant, "black_gold")
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn the_shared_gallery_keeps_the_newest_twenty_of_each_layout() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    // `keep_upload` keeps what it is given (an upload is already cut and
    // encoded by then): any bytes do here.
    let bytes = |n: u8| vec![n; 16];
    let first = cards::keep_upload(&e.db, &scope, "glass", &bytes(0), ADMIN, AT).await?;
    // The other group uses the first one.
    e.handle(
        &callback(1, OTHER_ADMIN, &format!("carda:{OTHER}:glass:mine:{first}")),
        AT,
    )
    .await?;
    for n in 1..=cards::GALLERY_UPLOADS as u8 {
        cards::keep_upload(&e.db, &scope, "glass", &bytes(n), ADMIN, AT + n as i64).await?;
    }
    let uploads = cards::gallery_uploads(&e.db, &e.tenant, "glass").await?;
    assert_eq!(uploads.len(), cards::GALLERY_UPLOADS);
    // Newest first; the oldest went, and the group using it keeps it.
    assert_eq!(uploads[0].id, cards::upload_id(&bytes(20)));
    assert!(!uploads.iter().any(|u| u.id == first));
    assert_eq!(
        cards::art(&e.db, &e.scope(OTHER), "glass")
            .await?
            .background,
        Some(bytes(0))
    );
    // The same picture again moves to the front instead of adding one.
    cards::keep_upload(&e.db, &scope, "glass", &bytes(1), MEMBER, AT + 100).await?;
    let uploads = cards::gallery_uploads(&e.db, &e.tenant, "glass").await?;
    assert_eq!(uploads.len(), cards::GALLERY_UPLOADS);
    assert_eq!(uploads[0].id, cards::upload_id(&bytes(1)));
    assert_eq!(uploads[0].uploaded_by, ADMIN, "still its first uploader's");
    // Each layout has its own; glass, which has no presets, now offers its
    // gallery too.
    assert!(
        cards::gallery_uploads(&e.db, &e.tenant, "black_gold")
            .await?
            .is_empty()
    );
    let menu = e
        .handle(&callback(2, ADMIN, &format!("carda:{CHAT}:glass")), AT)
        .await?;
    assert!(callbacks(&menu).contains(&format!("carda:{CHAT}:glass:lib")));
    // An overlay never joins the gallery.
    *api.file.lock().unwrap() = Some(picture(60));
    e.handle(&callback(3, ADMIN, &format!("carda:{CHAT}:glass:fg")), AT)
        .await?;
    e.handle(&document(4, ADMIN), AT + 200).await?;
    assert!(cards::art(&e.db, &scope, "glass").await?.overlay.is_some());
    let uploads = cards::gallery_uploads(&e.db, &e.tenant, "glass").await?;
    assert_eq!(uploads.len(), cards::GALLERY_UPLOADS);
    assert_eq!(uploads[0].id, cards::upload_id(&bytes(1)));
    Ok(())
}

/// 頭像虛化 (1.1 補六十四) is one more layout to pick: once the group picks
/// it for 普通 members, their card comes in it, with the fields every
/// layout has and no platform call of its own.
#[tokio::test]
async fn the_blur_layout_is_picked_like_any_other() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(
        &callback(1, OWNER, &format!("s:{CHAT}:card:style_normal:blur")),
        AT,
    )
    .await?;
    e.handle(&mention(2, ADMIN, MEMBER), AT + 60).await?;
    let card = queued(&e).await?.pop().unwrap();
    assert_eq!(card["style"], "blur");
    assert_eq!(card["details"]["group"], "甲群");
    let own_lookups = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, b)| m == "getChat" && b["chat_id"] == MEMBER)
        .count();
    assert_eq!(own_lookups, 0, "nothing asked beyond a card's");
    Ok(())
}
