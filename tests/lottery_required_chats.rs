//! 抽獎's 必須加入的群組或頻道 when the platform will not answer for a chat
//! (10-03): the bot is not its administrator, or was removed from it. The
//! platform's refusal used to go out as it came: whoever pressed 參加抽獎
//! had the click tried three times and ended with 「操作未完成」, and nobody
//! could enter. Passing such a chat over, as 發言檢查 does, would let in
//! whoever had not joined, so the entry is refused and says why; and each
//! chat is asked about when the list is entered, and again at publication,
//! so that it is refused there and named.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor::error_text,
        engine::Engine,
        settings,
    },
    content::library::{self, Record},
    db::{Database, now, now_millis},
    engagement::lottery::{self, Kind, Lottery},
    model::{Effect, Update},
    runtime::{self, execute_job_at},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The group the lottery is held in.
const CHAT: i64 = -1001;
/// A channel, public as @OurNews.
const NEWS: i64 = -100555;
/// Another group.
const CLUB: i64 = -100556;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

const UNCONFIRMED: [&str; 3] = [
    "暫時無法確認你是否已加入指定群組或頻道，請聯絡管理員。",
    "暂时无法确认你是否已加入指定群组或频道，请联系管理员。",
    "We cannot confirm right now whether you have joined the required group or channel. Please contact an administrator.",
];
const NOT_JOINED: [&str; 3] = [
    "請先加入指定群組或頻道。",
    "请先加入指定群组或频道。",
    "Join the required group or channel first.",
];

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// (chat, member) pairs: who has joined what.
    joined: Mutex<HashSet<(i64, i64)>>,
    /// What getChat tells of a chat other than the lottery's group, by its
    /// number or its @name as asked; one not listed is refused.
    chats: Mutex<HashMap<String, Value>>,
    /// Chats this bot is an administrator of.
    administered: Mutex<HashSet<i64>>,
    /// What asking who is in a chat fails with, instead of an answer.
    membership_fails: Mutex<HashMap<i64, ApiError>>,
    /// What describing a chat fails with, instead of an answer.
    description_fails: Mutex<HashMap<String, ApiError>>,
}
/// A chat as a request names it: its number or its @name.
fn named(chat: &Value) -> String {
    chat.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| chat.to_string())
}
impl Api {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    }
    /// Every answer given to this click.
    fn answers(&self, id: &str) -> Vec<Value> {
        self.calls("answerCallbackQuery")
            .into_iter()
            .filter(|b| b["callback_query_id"] == id)
            .collect()
    }
    /// The chat is known to the platform under each of these names.
    fn chat(&self, names: &[&str], info: Value) {
        for name in names {
            self.chats
                .lock()
                .unwrap()
                .insert((*name).to_owned(), info.clone());
        }
    }
    fn administers(&self, chat: i64) {
        self.administered.lock().unwrap().insert(chat);
    }
    fn joins(&self, chat: i64, member: i64) {
        self.joined.lock().unwrap().insert((chat, member));
    }
    fn membership_fails(&self, chat: i64, failure: ApiError) {
        self.membership_fails.lock().unwrap().insert(chat, failure);
    }
    /// How often the platform was asked about this chat (by its number or
    /// its @name), by any method.
    fn asked_about(&self, chat: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, b)| named(&b["chat_id"]) == chat)
            .count()
    }
    /// How often the platform was asked about any chat but the lottery's
    /// group and the owner's private chat.
    fn asked_elsewhere(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| {
                matches!(m.as_str(), "getChat" | "getChatMember")
                    && b["chat_id"] != CHAT
                    && b["chat_id"] != OWNER
            })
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
            "getChatMember" if chat != CHAT => {
                if let Some(failure) = self.membership_fails.lock().unwrap().get(&chat) {
                    return Err(failure.clone());
                }
                let user = body["user_id"].as_i64().unwrap();
                if user == BOT && self.administered.lock().unwrap().contains(&chat) {
                    json!({"status":"administrator","can_invite_users":true,"user":{"id":BOT}})
                } else if self.joined.lock().unwrap().contains(&(chat, user)) {
                    json!({"status":"member","user":{"id":user}})
                } else {
                    json!({"status":"left","user":{"id":user}})
                }
            }
            "getChatMember" if body["user_id"] == OWNER => {
                json!({"status":"creator","user":{"id":OWNER}})
            }
            "getChatMember" if body["user_id"] == BOT => {
                json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true})
            }
            "getChatMember" => json!({"status":"member","user":{"id":body["user_id"]}}),
            "getChat" if chat != CHAT => {
                let name = named(&body["chat_id"]);
                if let Some(failure) = self.description_fails.lock().unwrap().get(&name) {
                    return Err(failure.clone());
                }
                match self.chats.lock().unwrap().get(&name) {
                    Some(info) => info.clone(),
                    None => return Err(rejected(400)),
                }
            }
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"兔測",
                "permissions":{"can_send_messages":true}}),
            "getChatMemberCount" => json!(321),
            "getUserProfilePhotos" => json!({"total_count":1,"photos":[]}),
            "sendMessage" | "sendDice" => {
                json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}})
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
fn rejected(code: i64) -> ApiError {
    ApiError::Rejected {
        code,
        retry_after: None,
    }
}
/// What asking again cannot change: a chat the bot does not administer
/// (400), one it was removed from (403), one outside the deployment's scope.
fn refusals() -> [ApiError; 3] {
    [rejected(400), rejected(403), ApiError::ScopeDenied]
}
/// What the next asking may be answered: nothing is said, the update is kept.
fn passing_faults() -> [ApiError; 4] {
    [
        ApiError::Rejected {
            code: 429,
            retry_after: Some(3),
        },
        rejected(502),
        ApiError::Transport,
        ApiError::InvalidResponse,
    ]
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    api.chat(
        &[&NEWS.to_string(), "@OurNews"],
        json!({"id":NEWS,"type":"channel","title":"官方頻道","username":"OurNews"}),
    );
    api.chat(
        &[&CLUB.to_string()],
        json!({"id":CLUB,"type":"supergroup","title":"同好群"}),
    );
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
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// What the person is told, in each language.
fn told(error: &anyhow::Error) -> [String; 3] {
    ["zh-TW", "zh-CN", "en"].map(|language| {
        error_text(error, language).unwrap_or_else(|| panic!("nothing to tell: {error}"))
    })
}
/// Nothing to tell anyone: the update is kept and tried again.
fn untold(error: &anyhow::Error) -> bool {
    ["zh-TW", "zh-CN", "en"]
        .iter()
        .all(|language| error_text(error, language).is_none())
}

// Entering.

/// A lottery under way in the group, entered with a button.
async fn held(e: &Engine, lottery: Lottery, at: i64) -> Result<Lottery> {
    lottery::create(&e.db, &e.scope(CHAT), &lottery, at).await?;
    Ok(lottery)
}
fn requiring(chats: &[i64]) -> Lottery {
    Lottery {
        required_chats: chats.to_vec(),
        ..Default::default()
    }
}
/// The member presses 參加抽獎 under the announcement in the group.
fn enters(id: i64, lottery: &Lottery) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("tap{id}"),
        "from":{"id":MEMBER,"first_name":"Member"},"data":format!("lottery:{}", lottery.id),
        "message":{"message_id":900,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup","title":"兔測"},
            "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"announcement"}}}),
    )
    .unwrap()
}
/// The member rolls a six in the group.
fn rolls(id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"兔測"},
        "from":{"id":MEMBER,"first_name":"Member"},"text":"",
        "dice":{"emoji":"🎲","value":6}}}))
    .unwrap()
}
async fn entries(e: &Engine, lottery: &Lottery) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"),
    )
    .bind(&lottery.id)
    .fetch_one(&e.db.pool)
    .await?)
}
/// What the click was answered with.
fn answered(effects: &[Effect]) -> &str {
    assert_eq!(effects[0].method, "answerCallbackQuery", "{effects:?}");
    effects[0].body["text"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn an_entrant_is_held_to_every_chat_the_lottery_names() -> Result<()> {
    let (e, api) = setup().await?;
    let lot = held(&e, requiring(&[NEWS, CLUB]), AT).await?;
    // In neither, then in one of the two: told to join, as ever.
    let error = e.handle(&enters(1, &lot), AT).await.unwrap_err();
    assert_eq!(told(&error), NOT_JOINED);
    api.joins(NEWS, MEMBER);
    let error = e.handle(&enters(2, &lot), AT).await.unwrap_err();
    assert_eq!(told(&error), NOT_JOINED);
    assert_eq!(entries(&e, &lot).await?, 0);
    // In both: entered, once.
    api.joins(CLUB, MEMBER);
    assert_eq!(
        answered(&e.handle(&enters(3, &lot), AT).await?),
        "參加成功。"
    );
    assert_eq!(
        answered(&e.handle(&enters(4, &lot), AT).await?),
        "已參加過此抽獎。"
    );
    assert_eq!(entries(&e, &lot).await?, 1);
    Ok(())
}

#[tokio::test]
async fn an_entry_is_refused_with_its_reason_when_a_chat_cannot_be_asked_about() -> Result<()> {
    for refusal in refusals() {
        let (e, api) = setup().await?;
        let lot = held(&e, requiring(&[NEWS]), AT).await?;
        // One who has joined cannot be told from one who has not: neither
        // enters, and both are told what to do about it.
        api.joins(NEWS, MEMBER);
        api.membership_fails(NEWS, refusal.clone());
        let error = e.handle(&enters(1, &lot), AT).await.unwrap_err();
        assert_eq!(told(&error), UNCONFIRMED, "{refusal:?}");
        assert_eq!(entries(&e, &lot).await?, 0, "{refusal:?}");
        // The chat was asked about once.
        assert_eq!(api.asked_about(&NEWS.to_string()), 1, "{refusal:?}");
        // The bot an administrator there again: the same button enters,
        // with nothing set anew.
        api.membership_fails.lock().unwrap().clear();
        assert_eq!(
            answered(&e.handle(&enters(2, &lot), AT).await?),
            "參加成功。",
            "{refusal:?}"
        );
        assert_eq!(entries(&e, &lot).await?, 1, "{refusal:?}");
    }
    Ok(())
}

#[tokio::test]
async fn the_chats_are_asked_about_in_order_and_the_first_at_fault_decides() -> Result<()> {
    let (e, api) = setup().await?;
    api.membership_fails(NEWS, rejected(403));
    // The chat that answers comes first and the member is not in it: that
    // is what they are told, and the other is not asked about.
    let lot = held(&e, requiring(&[CLUB, NEWS]), AT).await?;
    let error = e.handle(&enters(1, &lot), AT).await.unwrap_err();
    assert_eq!(told(&error), NOT_JOINED);
    assert_eq!(api.asked_about(&NEWS.to_string()), 0);
    // In it: the chat that cannot be asked about still keeps them out.
    api.joins(CLUB, MEMBER);
    let error = e.handle(&enters(2, &lot), AT).await.unwrap_err();
    assert_eq!(told(&error), UNCONFIRMED);
    assert_eq!(entries(&e, &lot).await?, 0);
    // The other way round: refused at the first, the second not asked about.
    let lot = held(&e, requiring(&[NEWS, CLUB]), AT).await?;
    let asked = api.asked_about(&CLUB.to_string());
    let error = e.handle(&enters(3, &lot), AT).await.unwrap_err();
    assert_eq!(told(&error), UNCONFIRMED);
    assert_eq!(api.asked_about(&CLUB.to_string()), asked);
    Ok(())
}

#[tokio::test]
async fn a_rate_limit_or_a_lost_connection_still_fails_the_entry_to_be_tried_again() -> Result<()> {
    for failure in passing_faults() {
        let (e, api) = setup().await?;
        let lot = held(&e, requiring(&[NEWS]), AT).await?;
        api.joins(NEWS, MEMBER);
        api.membership_fails(NEWS, failure.clone());
        let error = e.handle(&enters(1, &lot), AT).await.unwrap_err();
        assert!(untold(&error), "{failure:?}");
        assert_eq!(entries(&e, &lot).await?, 0, "{failure:?}");
        // Answered the next time, the same click enters.
        api.membership_fails.lock().unwrap().clear();
        assert_eq!(
            answered(&e.handle(&enters(1, &lot), AT).await?),
            "參加成功。",
            "{failure:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_dice_roll_is_not_counted_while_a_required_chat_cannot_be_asked_about() -> Result<()> {
    let (e, api) = setup().await?;
    let dice = held(
        &e,
        Lottery {
            kind: Kind::Dice,
            ..requiring(&[NEWS])
        },
        AT,
    )
    .await?;
    api.joins(NEWS, MEMBER);
    api.membership_fails(NEWS, rejected(403));
    // The button under the announcement says why.
    let error = e.handle(&enters(1, &dice), AT).await.unwrap_err();
    assert_eq!(told(&error), UNCONFIRMED);
    // The roll itself is not an entry, and the group is told nothing, as
    // for any roll that does not count.
    let effects = e.handle(&rolls(2), AT).await?;
    assert!(
        effects.iter().all(|x| x.method != "sendMessage"),
        "{effects:?}"
    );
    assert_eq!(entries(&e, &dice).await?, 0);
    // Asked about again and answered: the button shows what to roll, and
    // the next roll counts.
    api.membership_fails.lock().unwrap().clear();
    assert!(answered(&e.handle(&enters(3, &dice), AT).await?).contains('🎲'));
    e.handle(&rolls(4), AT).await?;
    assert_eq!(entries(&e, &dice).await?, 1);
    Ok(())
}

/// Wait up to five seconds for `done`.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
/// One round of the bot's work on what is in its inbox: the runtime's
/// pickup, handling and error feedback, then every job left.
async fn round(e: &Engine) -> Result<()> {
    runtime::process_pending(e, &tokio::sync::Notify::new(), &CancellationToken::new()).await?;
    for _ in 0..50 {
        let Some(job) = e.db.claim_job(&e.tenant, now() + 1).await? else {
            break;
        };
        execute_job_at(e, &job, now() + 1).await?;
    }
    Ok(())
}
/// Where the update stands in the inbox, and how often it was tried.
async fn inbox(e: &Engine, update: &Update) -> Result<(String, i64)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state,attempts FROM inbox WHERE tenant=? AND update_id=?"),
    )
    .bind(&e.tenant)
    .bind(update.update_id)
    .fetch_one(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn the_member_is_told_at_the_first_attempt_instead_of_after_three() -> Result<()> {
    let (e, api) = setup().await?;
    // The member reads Simplified Chinese.
    let member: gouer::model::User =
        serde_json::from_value(json!({"id":MEMBER,"is_bot":false,"first_name":"Member"}))?;
    e.db.save_user(&e.tenant, &member).await?;
    e.db.set_preferences(&e.tenant, MEMBER, "zh-CN", "Asia/Shanghai")
        .await?;
    let lot = held(&e, requiring(&[NEWS]), now()).await?;
    api.joins(NEWS, MEMBER);

    // Refused by the platform: one attempt, one pop-up that says why.
    api.membership_fails(NEWS, rejected(403));
    let tap = enters(1, &lot);
    e.db.receive_at_ms(&e.tenant, &tap, now_millis()).await?;
    round(&e).await?;
    eventually("the click's answer", || !api.answers("tap1").is_empty()).await;
    let answers = api.answers("tap1");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["text"], UNCONFIRMED[1]);
    assert_eq!(answers[0]["show_alert"], true);
    assert_eq!(inbox(&e, &tap).await?, ("done".to_owned(), 1));
    assert_eq!(api.asked_about(&NEWS.to_string()), 1);
    assert_eq!(entries(&e, &lot).await?, 0);

    // A lost connection is tried three times, as before, and only then
    // given up with the words for anything that did not complete.
    api.membership_fails(NEWS, ApiError::Transport);
    let tap = enters(2, &lot);
    e.db.receive_at_ms(&e.tenant, &tap, now_millis()).await?;
    round(&e).await?;
    assert!(api.answers("tap2").is_empty());
    assert_eq!(inbox(&e, &tap).await?, ("pending".to_owned(), 1));
    round(&e).await?;
    round(&e).await?;
    eventually("the click's answer", || !api.answers("tap2").is_empty()).await;
    let answers = api.answers("tap2");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(
        answers[0]["text"],
        "操作未完成。请确认权限与设置，并重新打开菜单。"
    );
    assert_eq!(inbox(&e, &tap).await?, ("failed".to_owned(), 3));
    assert_eq!(api.asked_about(&NEWS.to_string()), 4);
    Ok(())
}

// Entering the list, and publishing.

/// The owner presses a button of the private editor.
fn presses(id: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),
        "from":{"id":OWNER,"first_name":"Owner"},"data":data,
        "message":{"message_id":900,"date":AT,"chat":{"id":OWNER,"type":"private"},
            "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"menu"}}}),
    )
    .unwrap()
}
/// The owner types this in the private chat.
fn types(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":OWNER,"type":"private"},
        "from":{"id":OWNER,"first_name":"Owner"},"text":text}}))
    .unwrap()
}
/// A lottery draft of the group's; `request` tells one from another.
async fn draft(e: &Engine, request: &str) -> Result<Record> {
    library::create(&e.db, &e.scope(CHAT), "lot", OWNER, request, AT).await
}
async fn current(e: &Engine, record: &Record) -> Result<Record> {
    library::get(&e.db, &e.tenant, &record.id).await
}
/// The owner opens the draft's 必須加入的群組或頻道 input.
async fn opened(e: &Engine, record: &Record) -> Result<Vec<Effect>> {
    let record = current(e, record).await?;
    e.handle(
        &presses(
            800,
            &format!("ed:{}:{}:required_chats", record.id, record.revision),
        ),
        AT,
    )
    .await
}
/// The list the draft keeps.
async fn kept(e: &Engine, record: &Record) -> Result<Value> {
    Ok(current(e, record).await?.body["required_chats"].clone())
}
async fn input_open(e: &Engine) -> Result<bool> {
    Ok(settings::session(&e.db, &e.tenant, OWNER, AT)
        .await?
        .is_some())
}
/// The entry is refused with something to tell the owner in every
/// language, nothing is kept, and the input stays open to be corrected.
async fn refused(e: &Engine, record: &Record, id: i64, text: &str) -> Result<[String; 3]> {
    let before = current(e, record).await?;
    let error = e.handle(&types(id, text), AT).await.unwrap_err();
    let after = current(e, record).await?;
    assert_eq!(
        (after.body, after.revision),
        (before.body, before.revision),
        "{text}"
    );
    assert!(input_open(e).await?, "{text}");
    Ok(told(&error))
}
const NOT_FOUND: [&str; 3] = [
    "找不到這個群組或頻道。請確認編號或 @帳號，並先把機器人加為它的管理員。",
    "找不到这个群组或频道。请确认编号或 @用户名，并先把机器人加为它的管理员。",
    "This group or channel could not be found. Check its ID or @username, and make the bot an administrator there first.",
];
const NOT_ADMINISTERED: [&str; 3] = [
    "機器人不是這個群組或頻道的管理員。請先把機器人加為它的管理員。",
    "机器人不是这个群组或频道的管理员。请先把机器人加为它的管理员。",
    "The bot is not an administrator of this group or channel. Make it one there first.",
];
/// The message with the line it is about in front, in each language.
fn about(line: &str, message: [&str; 3]) -> [String; 3] {
    [
        format!("{line}：{}", message[0]),
        format!("{line}：{}", message[1]),
        format!("{line}: {}", message[2]),
    ]
}

#[tokio::test]
async fn a_chat_is_asked_about_before_the_list_is_kept() -> Result<()> {
    let (e, api) = setup().await?;
    let record = draft(&e, "draft").await?;
    opened(&e, &record).await?;

    // Neither a number nor an @name: the platform is not asked.
    let told = refused(&e, &record, 1, "our news").await?;
    assert_eq!(
        told,
        about(
            "our news",
            [
                "請輸入群組識別碼或 @帳號。",
                "请输入群组 ID 或 @账号。",
                "Enter a group ID or @username.",
            ]
        )
    );
    assert_eq!(api.asked_elsewhere(), 0);
    // Whatever was pasted is quoted only as far as a chat's name could go.
    let pasted = "抽".repeat(100);
    let told = refused(&e, &record, 2, &pasted).await?;
    assert_eq!(
        told[0],
        about(&"抽".repeat(40), ["請輸入群組識別碼或 @帳號。"; 3])[0]
    );

    // A number, and an @name, the platform does not know.
    assert_eq!(
        refused(&e, &record, 3, "-100777").await?,
        about("-100777", NOT_FOUND)
    );
    assert_eq!(
        refused(&e, &record, 4, "@nobody").await?,
        about("@nobody", NOT_FOUND)
    );
    // A member's number: no group or channel.
    api.chat(
        &[&MEMBER.to_string()],
        json!({"id":MEMBER,"type":"private","first_name":"Member"}),
    );
    assert_eq!(
        refused(&e, &record, 5, &MEMBER.to_string()).await?,
        about(
            "42",
            [
                "必須指定群組或頻道。",
                "必须指定群组或频道。",
                "Specify a group or channel."
            ]
        )
    );

    // A channel the bot is not an administrator of: it could not tell who
    // has joined. Named as it was typed.
    assert_eq!(
        refused(&e, &record, 6, &NEWS.to_string()).await?,
        about("-100555", NOT_ADMINISTERED)
    );
    assert_eq!(
        refused(&e, &record, 7, "@OurNews").await?,
        about("@OurNews", NOT_ADMINISTERED)
    );
    // Removed from it, the platform refuses the question itself: the same.
    api.membership_fails(NEWS, rejected(403));
    assert_eq!(
        refused(&e, &record, 8, &NEWS.to_string()).await?,
        about("-100555", NOT_ADMINISTERED)
    );
    api.membership_fails.lock().unwrap().clear();

    // An administrator there: kept by its number, and the input closes.
    api.administers(NEWS);
    e.handle(&types(9, " @OurNews \n"), AT).await?;
    assert_eq!(kept(&e, &record).await?, json!([NEWS]));
    assert!(!input_open(&e).await?);

    // Of two, the one at fault is named and neither is kept. A group is
    // held to the same as a channel.
    opened(&e, &record).await?;
    assert_eq!(
        refused(&e, &record, 10, &format!("{NEWS}\n{CLUB}")).await?,
        about("-100556", NOT_ADMINISTERED)
    );
    assert_eq!(kept(&e, &record).await?, json!([NEWS]));
    // Both administered: kept in the order typed, the same chat once
    // though it was named twice.
    api.administers(CLUB);
    e.handle(&types(11, &format!("{CLUB}\n@OurNews\n{NEWS}")), AT)
        .await?;
    assert_eq!(kept(&e, &record).await?, json!([CLUB, NEWS]));

    // 「-」 clears the list without asking about anything.
    opened(&e, &record).await?;
    let asked = api.asked_elsewhere();
    e.handle(&types(12, "-"), AT).await?;
    assert_eq!(kept(&e, &record).await?, json!([]));
    assert_eq!(api.asked_elsewhere(), asked);
    Ok(())
}

#[tokio::test]
async fn a_lookup_that_fails_for_now_keeps_nothing_and_is_tried_again() -> Result<()> {
    for failure in passing_faults() {
        // Describing the chat, then asking about the bot in it.
        for describing in [true, false] {
            let (e, api) = setup().await?;
            api.administers(NEWS);
            let record = draft(&e, "draft").await?;
            opened(&e, &record).await?;
            if describing {
                api.description_fails
                    .lock()
                    .unwrap()
                    .insert(NEWS.to_string(), failure.clone());
            } else {
                api.membership_fails(NEWS, failure.clone());
            }
            let before = current(&e, &record).await?;
            let error = e
                .handle(&types(1, &NEWS.to_string()), AT)
                .await
                .unwrap_err();
            // Not the owner's mistake: nothing is said, the update is retried.
            assert!(untold(&error), "{failure:?} {describing}");
            let after = current(&e, &record).await?;
            assert_eq!((after.body, after.revision), (before.body, before.revision));
            // The same entry, once the platform answers.
            api.description_fails.lock().unwrap().clear();
            api.membership_fails.lock().unwrap().clear();
            e.handle(&types(1, &NEWS.to_string()), AT).await?;
            assert_eq!(kept(&e, &record).await?, json!([NEWS]));
        }
    }
    Ok(())
}

#[tokio::test]
async fn more_than_twenty_lines_are_refused_before_any_is_asked_about() -> Result<()> {
    let (e, api) = setup().await?;
    let record = draft(&e, "draft").await?;
    opened(&e, &record).await?;
    let chats: Vec<i64> = (0..21).map(|n| -100_900 - n).collect();
    for chat in &chats {
        api.chat(
            &[&chat.to_string()],
            json!({"id":chat,"type":"channel","title":"C"}),
        );
        api.administers(*chat);
    }
    let lines = |ids: &[i64]| {
        ids.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        refused(&e, &record, 1, &lines(&chats)).await?,
        [
            "最多 20 個群組或頻道。",
            "最多 20 个群组或频道。",
            "Up to 20 groups or channels.",
        ]
    );
    assert_eq!(api.asked_elsewhere(), 0);
    // Twenty are kept.
    e.handle(&types(2, &lines(&chats[..20])), AT).await?;
    assert_eq!(kept(&e, &record).await?, json!(&chats[..20]));
    Ok(())
}

#[tokio::test]
async fn the_input_says_what_the_bot_needs_in_the_chats_it_is_given() -> Result<()> {
    let (e, _) = setup().await?;
    let record = draft(&e, "draft").await?;
    for (language, needs) in [
        (
            "zh-TW",
            "每行輸入一個群組／頻道識別碼或 @帳號。輸入 - 清空。\n機器人要先是該群組或頻道的管理員，才查得到成員有沒有加入；查不到的不會存檔。",
        ),
        (
            "zh-CN",
            "每行输入一个群组／频道编号或 @用户名。输入 - 清空。\n机器人要先是该群组或频道的管理员，才查得到成员有没有加入；查不到的不会保存。",
        ),
        (
            "en",
            "One group/channel ID or @username per line. Enter - to clear.\nThe bot must be an administrator of the group or channel to tell who has joined; one it cannot check is not saved.",
        ),
    ] {
        e.handle(&types(1, &format!("/language {language}")), AT)
            .await?;
        let prompt = opened(&e, &record)
            .await?
            .iter()
            .filter_map(|x| x.body["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(prompt.contains(needs), "{language}: {prompt}");
    }
    Ok(())
}

/// The owner confirms publishing the draft as it stands.
async fn publishes(e: &Engine, record: &Record, id: i64) -> Result<Vec<Effect>> {
    let record = current(e, record).await?;
    e.handle(
        &presses(
            id,
            &format!("ed:{}:{}:yes_publish", record.id, record.revision),
        ),
        AT,
    )
    .await
}
/// A draft holding this list as one kept before the list was asked about.
async fn kept_earlier(
    e: &Engine,
    request: &str,
    chats: &[i64],
    change: impl Fn(&mut Value),
) -> Result<Record> {
    let record = draft(e, request).await?;
    let mut body = record.body.clone();
    body["required_chats"] = json!(chats);
    change(&mut body);
    library::save(&e.db, &record, body, "draft", OWNER, AT).await
}
/// Still a draft, with no lottery begun.
async fn unpublished(e: &Engine, record: &Record) -> Result<bool> {
    Ok(current(e, record).await?.state == "draft"
        && lottery::get(&e.db, &e.tenant, &record.id).await.is_err())
}

#[tokio::test]
async fn a_lottery_is_not_published_while_a_required_chat_cannot_be_asked_about() -> Result<()> {
    let (e, api) = setup().await?;
    // The conditions are locked once published, so this is the last place
    // to say so. The bot is not NEWS's administrator.
    let record = kept_earlier(&e, "first", &[CLUB, NEWS], |_| {}).await?;
    api.administers(CLUB);
    let error = publishes(&e, &record, 1).await.unwrap_err();
    assert_eq!(told(&error), about("-100555", NOT_ADMINISTERED));
    assert!(unpublished(&e, &record).await?);
    // Removed from it since the list was entered: the same.
    api.administers(NEWS);
    api.membership_fails(NEWS, rejected(403));
    let error = publishes(&e, &record, 2).await.unwrap_err();
    assert_eq!(told(&error), about("-100555", NOT_ADMINISTERED));
    assert!(unpublished(&e, &record).await?);
    // A fault that may pass says nothing and publishes nothing.
    api.membership_fails(NEWS, ApiError::Transport);
    let error = publishes(&e, &record, 3).await.unwrap_err();
    assert!(untold(&error));
    assert!(unpublished(&e, &record).await?);
    // An administrator of both: the same button publishes the same draft.
    api.membership_fails.lock().unwrap().clear();
    publishes(&e, &record, 4).await?;
    assert_eq!(current(&e, &record).await?.state, "published");
    let (_, published, state) = lottery::get(&e.db, &e.tenant, &record.id).await?;
    assert_eq!(state, "active");
    assert_eq!(published.required_chats, vec![CLUB, NEWS]);

    // A number the platform does not know.
    let wrong = kept_earlier(&e, "second", &[-100777], |_| {}).await?;
    let error = publishes(&e, &wrong, 5).await.unwrap_err();
    assert_eq!(told(&error), about("-100777", NOT_FOUND));
    assert!(unpublished(&e, &wrong).await?);
    Ok(())
}

#[tokio::test]
async fn a_lottery_without_entries_or_without_required_chats_asks_about_none() -> Result<()> {
    let (e, api) = setup().await?;
    // 邀請抽獎 has no entries: a list left from another type holds nobody
    // to anything, and is not asked about.
    let invite = kept_earlier(&e, "invite", &[NEWS], |body| {
        body["kind"] = json!("invite");
        body["closes_at"] = json!(AT + 3600);
    })
    .await?;
    publishes(&e, &invite, 1).await?;
    assert_eq!(current(&e, &invite).await?.state, "published");
    // No list: published as before.
    let plain = kept_earlier(&e, "plain", &[], |_| {}).await?;
    publishes(&e, &plain, 2).await?;
    assert_eq!(current(&e, &plain).await?.state, "published");
    assert_eq!(api.asked_elsewhere(), 0);
    Ok(())
}
