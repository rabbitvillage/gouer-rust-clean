//! 訪客機器人補刪 (10-06): a guest bot's answer that never reaches this bot
//! goes with the answers the group's rules remove. Each test replays what
//! the owner's host recorded, by message number.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::Update,
    moderation::rules::{Penalty, SpamSettings, SpeakSettings},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
/// The member who names the bots, and another who only talks.
const CALLER: i64 = 42;
const OTHER: i64 = 43;
/// Three guest bots: in no group, answering where they are named.
const BOTS: [i64; 3] = [801, 802, 803];

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// The numbers this bot's next messages get (500 once used up).
    numbers: Mutex<VecDeque<i64>>,
    /// Messages in the group that were never shown to the bot.
    hidden: Mutex<HashSet<i64>>,
    /// A send gets no answer back.
    lost: Mutex<bool>,
    /// How many times the platform cannot be asked about a message.
    deaf: Mutex<u32>,
}
impl Api {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, v)| v.clone())
            .collect()
    }
    /// Every message the bot asked the platform to delete.
    fn removed(&self) -> BTreeSet<i64> {
        let mut ids = BTreeSet::new();
        for body in self.calls("deleteMessage") {
            ids.extend(body["message_id"].as_i64());
        }
        for body in self.calls("deleteMessages") {
            ids.extend(
                body["message_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_i64),
            );
        }
        ids
    }
    /// The numbers the platform was asked about.
    fn asked(&self) -> Vec<i64> {
        self.calls("setMessageReaction")
            .iter()
            .filter_map(|body| body["message_id"].as_i64())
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
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
                }
                // A guest bot is no member of the group it answers in.
                Some(id) if BOTS.contains(&id) => json!({"status":"left"}),
                _ => json!({"status":"member"}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群"}),
            "sendMessage" => {
                if *self.lost.lock().unwrap() {
                    return Err(ApiError::Transport);
                }
                let id = self.numbers.lock().unwrap().pop_front().unwrap_or(500);
                json!({"message_id":id,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            // Clearing a reaction says whether the message is there.
            "setMessageReaction" => {
                let mut deaf = self.deaf.lock().unwrap();
                if *deaf > 0 {
                    *deaf -= 1;
                    return Err(ApiError::Transport);
                }
                if !self
                    .hidden
                    .lock()
                    .unwrap()
                    .contains(&body["message_id"].as_i64().unwrap())
                {
                    return Err(ApiError::Rejected {
                        code: 400,
                        retry_after: None,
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
/// A group whose 反垃圾 removes bots' messages, as the two groups on the host.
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
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            bots: true,
            ..Default::default()
        },
    )
    .await?;
    // The watch is as old as the test's clock, not the machine's.
    e.lookups.guests.born(AT * 1000 - 60_000);
    Ok((e, api))
}
fn message(kind: &str, id: i64, from: Value, at: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":at,"chat":{"id":CHAT,"type":kind},"from":from});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
/// A member's message.
fn said(id: i64, from: i64, at: i64, text: &str) -> Update {
    message(
        "supergroup",
        id,
        json!({"id":from,"first_name":"U","username":format!("user{from}")}),
        at,
        json!({"text":text}),
    )
}
/// The message that names the three bots (as on the host: nothing else).
fn call(id: i64, at: i64) -> Update {
    said(id, CALLER, at, "@spamalphabot @spambetabot @spamgammabot")
}
/// A guest bot's answer to `CALLER`.
fn answer_in(kind: &str, id: i64, bot: i64, at: i64) -> Update {
    message(
        kind,
        id,
        json!({"id":bot,"is_bot":true,"first_name":"进直播间当水军，一单给500","username":format!("b{bot}bot")}),
        at,
        json!({"text":"进直播间当水军，一单给500","guest_bot_caller_user":{"id":CALLER,"is_bot":false,"first_name":"Veronica"}}),
    )
}
fn answer(id: i64, bot: i64, at: i64) -> Update {
    answer_in("supergroup", id, bot, at)
}
/// Run every job due at `at`.
async fn drain(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
/// The bursts' jobs: (state, due time).
async fn looks(e: &Engine) -> Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state,due_at FROM jobs WHERE tenant=? AND kind='guest_sweep' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}
/// What was put on record as removed unseen.
async fn recorded(e: &Engine) -> Result<Vec<i64>> {
    let rows: Vec<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND chat_id=? AND action='guest_swept' ORDER BY created_at",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .flat_map(|row| {
            serde_json::from_str::<Value>(row).unwrap()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_i64)
                .collect::<Vec<_>>()
        })
        .collect())
}
fn set(ids: &[i64]) -> BTreeSet<i64> {
    ids.iter().copied().collect()
}

/// 示範群B 10-06 12:48:53: answers 469130 and 469132 came, 469131 between
/// them never did. It goes with them, with no need to ask the platform.
#[tokio::test]
async fn an_answer_never_shown_between_two_that_were_goes_with_them() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(103, BOTS[2], AT), AT).await?;
    drain(&e, AT).await?;
    // The rules remove what they were shown; the caller's message breaks none.
    assert_eq!(api.removed(), set(&[101, 103]));
    // One look for the burst, whatever the number of answers.
    assert_eq!(looks(&e).await?, vec![("pending".into(), AT + 2)]);
    drain(&e, AT + 2).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    assert_eq!(recorded(&e).await?, vec![102]);
    // The number above the last answer was asked about, and is not in use.
    assert_eq!(api.asked(), vec![104]);
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// 示範群D 10-06 12:44:50: answers 148033 and 148034 came, 148035 after them
/// never did, and nobody spoke for a minute. The platform says it is there;
/// it goes once updates were read long enough after.
#[tokio::test]
async fn the_last_answer_never_shown_is_asked_about_and_goes_once_updates_were_read_past_it()
-> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().insert(103);
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    // Two of the three bots named showed: one number is asked about, and
    // it is there.
    assert_eq!(api.asked(), vec![103]);
    // A member's message of that second may still be on its way.
    assert_eq!(api.removed(), set(&[101, 102]));
    assert_eq!(looks(&e).await?, vec![("pending".into(), AT + 4)]);
    // Updates read, but not yet six seconds after the platform's word.
    e.lookups.guests.read((AT + 2) * 1000 + 5_999);
    drain(&e, AT + 4).await?;
    assert_eq!(api.removed(), set(&[101, 102]));
    e.lookups.guests.read((AT + 2) * 1000 + 6_000);
    drain(&e, AT + 6).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    assert_eq!(recorded(&e).await?, vec![103]);
    // Asked once.
    assert_eq!(api.asked(), vec![103]);
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// The updates read are not enough while one of the group's waits in the
/// inbox: it may be the message in question.
#[tokio::test]
async fn nothing_goes_while_an_update_of_the_group_waits_in_the_inbox() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().insert(103);
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO inbox (tenant,update_id,body,received_at,received_at_ms,lane) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(900)
    .bind("{}")
    .bind(AT + 3)
    .bind((AT + 3) * 1000)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    e.lookups.guests.read((AT + 9) * 1000);
    drain(&e, AT + 4).await?;
    assert_eq!(api.removed(), set(&[101, 102]));
    sqlx::query(
        &e.db
            .sql("UPDATE inbox SET state='done' WHERE tenant=? AND update_id=900"),
    )
    .bind(&e.tenant)
    .execute(&e.db.pool)
    .await?;
    drain(&e, AT + 6).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    Ok(())
}

/// The number in use above the answers is a member's message on its way:
/// once handed over it is theirs, and stays.
#[tokio::test]
async fn a_members_message_on_its_way_is_not_taken_for_an_answer() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().insert(103);
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.asked(), vec![103]);
    // It arrives late, and the updates are read well past it.
    e.process(&said(103, OTHER, AT + 1, "有人在吗"), AT + 3)
        .await?;
    e.lookups.guests.read((AT + 20) * 1000);
    drain(&e, AT + 4).await?;
    drain(&e, AT + 10).await?;
    assert_eq!(api.removed(), set(&[101, 102]));
    assert!(recorded(&e).await?.is_empty());
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// 示範群D 10-05 13:27:47: the caller's message was removed with a warning
/// (發言檢查), whose notice took a number among the answers. The notice is
/// this bot's own and stays; the answers never shown under the one that
/// came go, down to the caller's message.
#[tokio::test]
async fn this_bots_own_notice_among_the_answers_stays() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "speak",
        &SpeakSettings {
            enabled: true,
            require_last_name: true,
            penalty: Penalty::Warn,
            ..Default::default()
        },
    )
    .await?;
    // The notice gets number 103, between the answers.
    api.numbers.lock().unwrap().push_back(103);
    e.process(&call(100, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.removed(), set(&[100]));
    assert_eq!(api.calls("sendMessage").len(), 1);
    // 101 and 102 never come; 104 does.
    e.process(&answer(104, BOTS[0], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.removed(), set(&[100, 101, 102, 104]));
    assert_eq!(recorded(&e).await?, vec![101, 102]);
    Ok(())
}

/// A send whose answer never came back may have gone out all the same, with
/// a number nobody knows: around it nothing is taken for an answer.
#[tokio::test]
async fn nothing_goes_around_a_send_whose_fate_is_unknown() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "speak",
        &SpeakSettings {
            enabled: true,
            require_last_name: true,
            penalty: Penalty::Warn,
            ..Default::default()
        },
    )
    .await?;
    *api.lost.lock().unwrap() = true;
    e.process(&call(100, AT), AT).await?;
    drain(&e, AT).await?;
    *api.lost.lock().unwrap() = false;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(103, BOTS[2], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    // 102 may be the warning's notice.
    assert_eq!(api.removed(), set(&[100, 101, 103]));
    assert!(api.asked().is_empty());
    assert!(recorded(&e).await?.is_empty());
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// A group whose rules let bots speak keeps guest bots' answers, shown or not.
#[tokio::test]
async fn nothing_is_looked_at_where_the_rules_keep_guest_answers() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "spam", &SpamSettings::default())
        .await?;
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(103, BOTS[2], AT), AT).await?;
    drain(&e, AT + 10).await?;
    assert!(api.removed().is_empty());
    assert!(looks(&e).await?.is_empty());
    Ok(())
}

/// What this bot was shown before it started is not known to it: an answer
/// from then has nothing looked at around it.
#[tokio::test]
async fn an_answer_from_before_the_bot_started_is_left_alone() -> Result<()> {
    let (e, api) = setup().await?;
    e.lookups.guests.born(AT * 1000);
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(103, BOTS[2], AT), AT).await?;
    drain(&e, AT + 10).await?;
    assert_eq!(api.removed(), set(&[101, 103]));
    assert!(looks(&e).await?.is_empty());
    Ok(())
}

/// A basic group shares its numbers with every other chat of the bot's: a
/// number missing there says nothing.
#[tokio::test]
async fn a_basic_group_has_nothing_looked_at() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&answer_in("group", 101, BOTS[0], AT), AT).await?;
    e.process(&answer_in("group", 103, BOTS[2], AT), AT).await?;
    drain(&e, AT + 10).await?;
    assert_eq!(api.removed(), set(&[101, 103]));
    assert!(looks(&e).await?.is_empty());
    Ok(())
}

/// Many numbers never shown is no burst of three bots: what was noted is
/// not to be trusted, and nothing goes.
#[tokio::test]
async fn too_many_numbers_never_shown_remove_none() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(110, BOTS[2], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.removed(), set(&[101, 110]));
    assert!(recorded(&e).await?.is_empty());
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// Without the caller's message nothing under the first answer is known to
/// be the burst's: only what is above it is looked at.
#[tokio::test]
async fn nothing_under_the_first_answer_goes_when_the_callers_message_is_not_known() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&said(98, OTHER, AT - 30, "早"), AT - 30).await?;
    // 99 and 100 never shown, the caller's own message among them.
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(103, BOTS[2], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    Ok(())
}

/// A look that comes late asks nothing: by then anything may have taken the
/// numbers above the answers.
#[tokio::test]
async fn a_late_look_asks_about_nothing() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().insert(103);
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    drain(&e, AT).await?;
    e.lookups.guests.read((AT + 60) * 1000);
    drain(&e, AT + 20).await?;
    assert!(api.asked().is_empty());
    assert_eq!(api.removed(), set(&[101, 102]));
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// The platform cannot be asked for a moment: asked again, while it still
/// means something.
#[tokio::test]
async fn the_platform_is_asked_again_when_it_could_not_be() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().insert(103);
    *api.deaf.lock().unwrap() = 1;
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.asked(), vec![103]);
    assert_eq!(looks(&e).await?, vec![("pending".into(), AT + 4)]);
    drain(&e, AT + 4).await?;
    assert_eq!(api.asked(), vec![103, 103]);
    e.lookups.guests.read((AT + 4) * 1000 + 6_000);
    drain(&e, AT + 6).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    Ok(())
}

/// A member speaks right after the answers: what is under their message and
/// was never shown goes at once, and nothing above it is the burst's.
#[tokio::test]
async fn a_member_speaking_after_the_answers_settles_what_is_under_their_message() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().extend([103, 105]);
    e.process(&call(100, AT), AT).await?;
    e.process(&answer(101, BOTS[0], AT), AT).await?;
    e.process(&answer(102, BOTS[1], AT), AT).await?;
    e.process(&said(104, OTHER, AT + 1, "这啥"), AT + 1).await?;
    drain(&e, AT + 1).await?;
    drain(&e, AT + 2).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    // 105 came after a member spoke: not asked about, not touched.
    assert!(api.asked().is_empty());
    Ok(())
}

/// 示範群B 10-03 11:35:22: the three bots named all answered, and another
/// bot of the group's posted its own notices right after (never shown to
/// this one, as no member bot's messages are). Nothing of the three is
/// missing: nothing is asked about, nothing goes.
#[tokio::test]
async fn nothing_goes_where_every_bot_named_answered() -> Result<()> {
    let (e, api) = setup().await?;
    api.hidden.lock().unwrap().extend([104, 105, 106]);
    e.process(&call(100, AT), AT).await?;
    for (id, bot) in [(101, BOTS[0]), (102, BOTS[1]), (103, BOTS[2])] {
        e.process(&answer(id, bot, AT), AT).await?;
    }
    e.lookups.guests.read((AT + 60) * 1000);
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    drain(&e, AT + 10).await?;
    assert_eq!(api.removed(), set(&[101, 102, 103]));
    assert!(api.asked().is_empty());
    assert_eq!(looks(&e).await?[0].0, "done");
    Ok(())
}

/// No more numbers go than answers are missing: of the two bots named one
/// showed, so of the two numbers never shown under its answer one goes,
/// the lowest.
#[tokio::test]
async fn no_more_numbers_go_than_bots_were_named_and_did_not_show() -> Result<()> {
    let (e, api) = setup().await?;
    // Two bots named, one shows; two numbers never shown lie under it.
    e.process(&said(100, CALLER, AT, "@spamalphabot @spambetabot 来"), AT)
        .await?;
    e.process(&answer(103, BOTS[0], AT), AT).await?;
    drain(&e, AT).await?;
    drain(&e, AT + 2).await?;
    // One answer is missing: the lowest number goes, the other stays.
    assert_eq!(api.removed(), set(&[101, 103]));
    assert_eq!(recorded(&e).await?, vec![101]);
    Ok(())
}

/// A member's message that names bots among other words counts them, each
/// once, three at most; a name that is no bot's does not count.
#[test]
fn the_bots_a_message_names_are_counted() {
    use gouer::moderation::guest::named;
    assert_eq!(named("@spamalphabot @spambetabot @spamgammabot"), 3);
    assert_eq!(named("看 @Spamalpha_Bot，还有@spamalpha_bot"), 1);
    assert_eq!(named("@a1bot @a2bot @a3bot @a4bot"), 3);
    assert_eq!(named("@someone 你好，邮箱 a@b.c"), 0);
    assert_eq!(named("@bot"), 0);
    assert_eq!(named("没有点名"), 0);
}

/// The platform's own words, as the owner's host got them on 10-06: it
/// refuses to clear a reaction that is not there either way, and says which
/// by how. A message there, shown to the bot or from before it joined, is
/// `REACTION_EMPTY` (`REACTION_INVALID` where the bot may not react); a
/// number not in use or deleted is `message to react not found`.
#[test]
fn the_platforms_refusal_says_whether_the_message_is_there() {
    use gouer::bot::api::exists_answer;
    let refused = |said: &str| json!({"ok":false,"error_code":400,"description":said});
    assert_eq!(
        exists_answer(&refused("Bad Request: REACTION_EMPTY")),
        Some(true)
    );
    assert_eq!(
        exists_answer(&refused("Bad Request: REACTION_INVALID")),
        Some(true)
    );
    assert_eq!(
        exists_answer(&refused("Bad Request: message to react not found")),
        Some(false)
    );
    assert_eq!(exists_answer(&json!({"ok":true,"result":true})), Some(true));
    // A chat that is not found has no message either.
    assert_eq!(
        exists_answer(&refused("Bad Request: chat not found")),
        Some(false)
    );
    // Anything else is no answer: nothing is removed on it.
    assert_eq!(
        exists_answer(
            &json!({"ok":false,"error_code":429,"description":"Too Many Requests: retry after 3"})
        ),
        None
    );
    assert_eq!(
        exists_answer(
            &json!({"ok":false,"error_code":403,"description":"Forbidden: bot was kicked from the supergroup chat"})
        ),
        None
    );
}

/// The asking is allowed where the deployment is limited to listed groups,
/// and nowhere else.
#[test]
fn the_asking_stays_within_the_enabled_groups() {
    let restricted = Access::parse("restricted", "-1001", "42").unwrap();
    let body = |chat: i64| json!({"chat_id":chat,"message_id":7,"reaction":[]});
    assert!(restricted.request("setMessageReaction", &body(-1001)));
    assert!(!restricted.request("setMessageReaction", &body(-1002)));
}
