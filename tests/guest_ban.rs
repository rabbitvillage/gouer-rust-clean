//! 訪客機器人全群封禁 (10-08): a guest bot whose answer a rule about what is
//! said removes is banned from every supergroup this bot serves, once; the
//! rule's own mute or kick is not sent to it; a bot that is a member of a
//! group stays one.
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
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
};

/// Two supergroups and a basic group, all bound to the bot.
const A: i64 = -1001;
const B: i64 = -1002;
const BASIC: i64 = -1003;
const AT: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
const OWNER: i64 = 2;
const CALLER: i64 = 42;
/// A guest bot: in no group, answering where it is named; and another.
const BOT: i64 = 801;
const OTHER: i64 = 802;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// What the guest bot is in a group, where it is not simply absent.
    standing: Mutex<HashMap<i64, Value>>,
    /// Groups where the platform will not say what the guest bot is.
    silent: Mutex<HashSet<i64>>,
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
    /// The groups the guest bot was banned from, one entry a ban.
    fn banned(&self) -> Vec<i64> {
        let mut chats: Vec<i64> = self
            .calls("banChatMember")
            .iter()
            .filter(|body| body["user_id"] == BOT)
            .filter_map(|body| body["chat_id"].as_i64())
            .collect();
        chats.sort_by_key(|chat| -chat);
        chats
    }
    fn removed(&self) -> BTreeSet<i64> {
        self.calls("deleteMessage")
            .iter()
            .filter_map(|body| body["message_id"].as_i64())
            .collect()
    }
    fn stands(&self, chat: i64, member: Value) {
        self.standing.lock().unwrap().insert(chat, member);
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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
                }
                Some(OTHER) => json!({"status":"left"}),
                Some(BOT) => {
                    if self.silent.lock().unwrap().contains(&chat) {
                        return Err(ApiError::Rejected {
                            code: 400,
                            retry_after: None,
                        });
                    }
                    self.standing
                        .lock()
                        .unwrap()
                        .get(&chat)
                        .cloned()
                        .unwrap_or_else(|| json!({"status":"left"}))
                }
                _ => json!({"status":"member"}),
            },
            "getChat" => {
                json!({"id":chat,"type":if chat == BASIC { "group" } else { "supergroup" },"title":"測試群"})
            }
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":chat}}),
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
/// 反垃圾 that removes bots' messages, with `penalty`.
fn spam(penalty: Penalty) -> SpamSettings {
    SpamSettings {
        enabled: true,
        bots: true,
        penalty,
        mute_seconds: 60,
        ..Default::default()
    }
}
/// The three groups bound; A's 反垃圾 removes bots' messages.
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
    for chat in [A, B, BASIC] {
        e.bind(chat, OWNER).await?;
    }
    e.db.put_settings(&e.scope(A), "spam", &spam(Penalty::Delete))
        .await?;
    e.lookups.guests.born(AT * 1000 - 60_000);
    Ok((e, api))
}
fn message(chat: i64, id: i64, from: Value, at: i64, extra: Value) -> Update {
    let mut message =
        json!({"message_id":id,"date":at,"chat":{"id":chat,"type":"supergroup"},"from":from});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    // Updates are numbered apart in each group.
    serde_json::from_value(json!({"update_id":id - chat * 1000,"message":message})).unwrap()
}
/// The guest bot's answer in `chat`, as the host records them since 10-08:
/// a rich message of headings, no text.
fn answer(chat: i64, id: i64, at: i64) -> Update {
    message(
        chat,
        id,
        json!({"id":BOT,"is_bot":true,"first_name":"SpamBot27","username":"spamdeltabot"}),
        at,
        json!({
            "rich_message":{"blocks":[{"type":"heading","size":1,"text":"🥰 只要你有抖音号 我就带你赚钱🥰"}]},
            "guest_bot_caller_user":{"id":CALLER,"is_bot":false,"first_name":"ساناز"},
        }),
    )
}
async fn drain(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
/// The bans queued for the guest bot: (group, state, why not sent).
async fn bans(e: &Engine) -> Result<Vec<(i64, String, String)>> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT chat_id,state,last_error FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY chat_id DESC,id",
    ))
    .bind(&e.tenant)
    .bind(format!("{}:guestban:%", e.tenant))
    .fetch_all(&e.db.pool)
    .await?)
}
async fn count(e: &Engine, sql: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(&e.db.sql(sql))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?)
}

/// 示範群B 10-08 21:16: the bot whose answer went unseen there had been
/// answering in 示範群A since the afternoon. Its first answer removed
/// anywhere bans it everywhere it can be: both supergroups, not the basic
/// group; for good; on each group's record.
#[tokio::test]
async fn an_answer_a_rule_removes_bans_the_bot_from_every_supergroup() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.removed(), BTreeSet::from([101]));
    assert_eq!(api.banned(), vec![A, B]);
    for body in api.calls("banChatMember") {
        // For good, and nothing of this bot's own bookkeeping is sent.
        let sent: Vec<&String> = body.as_object().unwrap().keys().collect();
        assert_eq!(sent, ["chat_id", "user_id"]);
    }
    assert_eq!(
        bans(&e).await?,
        vec![
            (A, "done".into(), String::new()),
            (B, "done".into(), String::new())
        ]
    );
    // On record once, where it was seen, and on both groups' 處置紀錄.
    let recorded: Vec<(i64, i64, String)> = sqlx::query_as(&e.db.sql(
        "SELECT chat_id,user_id,body FROM audit_log WHERE tenant=? AND action='guest_banned'",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(recorded.len(), 1);
    assert_eq!((recorded[0].0, recorded[0].1), (A, BOT));
    let body: Value = serde_json::from_str(&recorded[0].2)?;
    assert_eq!(
        body,
        json!({"bot":BOT,"username":"spamdeltabot","message":101,"rule":"spam","chats":2})
    );
    let logged: Vec<(i64, i64, i64, String, String)> = sqlx::query_as(&e.db.sql(
        "SELECT chat_id,actor,target,action,detail FROM moderation_log WHERE tenant=? ORDER BY chat_id DESC",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(logged.len(), 2);
    for (row, chat) in logged.iter().zip([A, B]) {
        assert_eq!((row.0, row.1, row.2, row.3.as_str()), (chat, 0, BOT, "ban"));
        assert_eq!(serde_json::from_str::<Value>(&row.4)?["source"], "guest");
    }
    Ok(())
}

/// 示範群B mutes what 反垃圾 removes, for a minute: sent after the ban, the
/// mute would lift it. A kick's release would too. The bot gets the ban
/// alone.
#[tokio::test]
async fn the_rules_own_mute_or_kick_is_not_sent_to_the_bot() -> Result<()> {
    for penalty in [Penalty::Mute, Penalty::Kick, Penalty::Ban] {
        let (e, api) = setup().await?;
        e.db.put_settings(&e.scope(A), "spam", &spam(penalty.clone()))
            .await?;
        e.process(&answer(A, 101, AT), AT).await?;
        drain(&e, AT).await?;
        // A kick's release, had it been queued, would be due by now.
        drain(&e, AT + 120).await?;
        assert_eq!(api.removed(), BTreeSet::from([101]), "{penalty:?}");
        assert!(api.calls("restrictChatMember").is_empty(), "{penalty:?}");
        assert!(api.calls("unbanChatMember").is_empty(), "{penalty:?}");
        assert_eq!(api.banned(), vec![A, B], "{penalty:?}");
        assert!(
            api.calls("banChatMember")
                .iter()
                .all(|body| body.get("until_date").is_none()),
            "{penalty:?}"
        );
    }
    Ok(())
}

/// A warning's notice still goes up, as for anyone; the mute its limit
/// brings is not sent.
#[tokio::test]
async fn a_warning_is_still_posted_and_its_penalty_at_the_limit_is_not_sent() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(A),
        "spam",
        &SpamSettings {
            warn_limit: 1,
            warn_action: Penalty::Mute,
            ..spam(Penalty::Warn)
        },
    )
    .await?;
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.removed(), BTreeSet::from([101]));
    assert_eq!(api.calls("sendMessage").len(), 1);
    assert!(api.calls("restrictChatMember").is_empty());
    assert_eq!(api.banned(), vec![A, B]);
    Ok(())
}

/// One ban a group a day, however many answers get through before it lands;
/// the next day a ban that did not hold is made up for, and one that did is
/// not sent again.
#[tokio::test]
async fn it_is_banned_once_a_day_and_a_ban_that_did_not_hold_is_made_up_for() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&answer(A, 101, AT), AT).await?;
    e.process(&answer(A, 102, AT + 1), AT + 1).await?;
    drain(&e, AT + 1).await?;
    e.process(&answer(A, 110, AT + 60), AT + 60).await?;
    drain(&e, AT + 60).await?;
    assert_eq!(api.removed(), BTreeSet::from([101, 102, 110]));
    assert_eq!(api.banned(), vec![A, B]);
    assert_eq!(
        count(
            &e,
            "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='guest_banned'"
        )
        .await?,
        1
    );
    // The next day it answers in A again (its ban there was lifted by
    // hand, say); in B it is still banned for good.
    api.stands(B, json!({"status":"kicked","until_date":0}));
    e.process(&answer(A, 201, AT + DAY), AT + DAY).await?;
    drain(&e, AT + DAY).await?;
    assert_eq!(api.banned(), vec![A, A, B]);
    let queued = bans(&e).await?;
    assert_eq!(queued.len(), 4);
    assert_eq!(
        queued[3],
        (B, "cancelled".into(), "banned here already".into())
    );
    Ok(())
}

/// A group bound later the same day, where the bot answers next: banned
/// there on that answer, and nowhere a second time.
#[tokio::test]
async fn a_group_joined_since_is_caught_up_on_the_bots_first_answer_there() -> Result<()> {
    let (e, api) = setup().await?;
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    const NEW: i64 = -1004;
    e.bind(NEW, OWNER).await?;
    e.db.put_settings(&e.scope(NEW), "spam", &spam(Penalty::Delete))
        .await?;
    e.process(&answer(NEW, 301, AT + 600), AT + 600).await?;
    drain(&e, AT + 600).await?;
    assert_eq!(api.banned(), vec![A, B, NEW]);
    Ok(())
}

/// The bot is a member of another group (its check-in bot, say): banning it
/// there would remove it. It stays, and is banned where it is none.
#[tokio::test]
async fn a_group_the_bot_is_a_member_of_keeps_it() -> Result<()> {
    for member in [
        json!({"status":"member"}),
        json!({"status":"administrator"}),
        json!({"status":"restricted","is_member":true}),
    ] {
        let (e, api) = setup().await?;
        api.stands(B, member.clone());
        e.process(&answer(A, 101, AT), AT).await?;
        drain(&e, AT).await?;
        assert_eq!(api.banned(), vec![A], "{member}");
        assert_eq!(
            bans(&e).await?[1],
            (B, "cancelled".into(), "the bot is a member here".into()),
            "{member}"
        );
        // Nothing on B's record.
        assert_eq!(
            count(&e, "SELECT COUNT(*) FROM moderation_log WHERE tenant=?").await?,
            1,
            "{member}"
        );
    }
    Ok(())
}

/// A bot that is a member of the group it answers in is no guest there: the
/// group's own penalty stands, and it is banned nowhere.
#[tokio::test]
async fn a_member_bot_of_the_group_gets_the_groups_own_penalty() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(A), "spam", &spam(Penalty::Mute))
        .await?;
    api.stands(A, json!({"status":"member"}));
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.removed(), BTreeSet::from([101]));
    assert_eq!(api.calls("restrictChatMember").len(), 1);
    assert!(api.banned().is_empty());
    assert!(bans(&e).await?.is_empty());
    Ok(())
}

/// A ban with an end (a kick under way) becomes one for good; where the
/// platform will not say what the bot is, it is left alone.
#[tokio::test]
async fn a_ban_with_an_end_is_made_for_good_and_an_unreadable_group_is_left() -> Result<()> {
    let (e, api) = setup().await?;
    api.stands(
        A,
        json!({"status":"restricted","is_member":false,"until_date":AT + 60}),
    );
    api.stands(B, json!({"status":"kicked","until_date":AT + 60}));
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.banned(), vec![A, B]);

    let (e, api) = setup().await?;
    api.silent.lock().unwrap().insert(B);
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.banned(), vec![A]);
    assert_eq!(
        bans(&e).await?[1],
        (
            B,
            "cancelled".into(),
            "the bot's standing here cannot be read".into()
        )
    );
    Ok(())
}

/// Only a rule about what is said bans. 發言檢查 (no picture on the bot's
/// profile) removes the answer and bans nobody; a group whose rules keep
/// the answer bans nobody either.
#[tokio::test]
async fn a_rule_about_who_speaks_bans_nobody_nor_a_group_that_keeps_the_answer() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(A), "spam", &SpamSettings::default())
        .await?;
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert!(api.removed().is_empty());
    assert!(api.banned().is_empty());
    e.db.put_settings(
        &e.scope(A),
        "speak",
        &SpeakSettings {
            enabled: true,
            require_last_name: true,
            penalty: Penalty::Delete,
            ..Default::default()
        },
    )
    .await?;
    e.process(&answer(A, 102, AT + 1), AT + 1).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.removed(), BTreeSet::from([102]));
    assert!(api.banned().is_empty());
    assert!(bans(&e).await?.is_empty());
    Ok(())
}

/// A deployment limited to listed groups bans in those alone.
#[tokio::test]
async fn groups_this_deployment_does_not_serve_are_not_reached() -> Result<()> {
    let (mut e, api) = setup().await?;
    e.access = Access::parse("restricted", "-1001", "2").unwrap();
    e.process(&answer(A, 101, AT), AT).await?;
    drain(&e, AT).await?;
    assert_eq!(api.banned(), vec![A]);
    assert_eq!(bans(&e).await?.len(), 1);
    Ok(())
}

/// Another bot answering beside it is banned on its own account.
#[tokio::test]
async fn each_bot_is_banned_on_its_own_answer() -> Result<()> {
    let (e, api) = setup().await?;
    let mut other = answer(A, 102, AT);
    if let Some(message) = other.message.as_mut() {
        message.from.as_mut().unwrap().id = OTHER;
    }
    e.process(&answer(A, 101, AT), AT).await?;
    e.process(&other, AT).await?;
    drain(&e, AT).await?;
    let banned: BTreeSet<(i64, i64)> = api
        .calls("banChatMember")
        .iter()
        .map(|body| {
            (
                body["chat_id"].as_i64().unwrap(),
                body["user_id"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        banned,
        BTreeSet::from([(A, BOT), (A, OTHER), (B, BOT), (B, OTHER)])
    );
    Ok(())
}
