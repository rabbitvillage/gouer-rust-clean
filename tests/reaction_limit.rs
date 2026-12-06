//! 表情回應上限 (10-04): a member's reactions to messages are counted by the
//! day and each one past the group's limit is punished (moderation::reactlimit).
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
    model::{Effect, Update},
    moderation::{
        nsfw,
        reactlimit::{self, Reaction, Settings, Today},
        rules::{CleanupSettings, Penalty},
    },
    runtime::{self, execute_job_at},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// The group's creator, who operates the bot.
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;

#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
    /// The chats' type; a supergroup unless set.
    kind: Mutex<Option<String>>,
    calls: Mutex<Vec<(String, Value)>>,
    unavailable: Mutex<bool>,
}
impl Api {
    fn member(&self, id: i64, value: Value) {
        self.members.lock().unwrap().insert(id, value);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, v)| v.clone())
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
        if *self.unavailable.lock().unwrap() && method == "getChatMember" {
            return Err(ApiError::Transport);
        }
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                self.members
                    .lock()
                    .unwrap()
                    .get(&user)
                    .cloned()
                    .unwrap_or_else(|| match user {
                        // The bot may restrict members; it has no right to
                        // delete messages, and the rule needs none.
                        BOT => json!({"status":"administrator","can_restrict_members":true}),
                        ADMIN => {
                            json!({"status":"creator","user":{"id":ADMIN,"first_name":"Admin"}})
                        }
                        _ => json!({"status":"member"}),
                    })
            }
            "getChat" => json!({"id":body["chat_id"],"title":"G",
                "type":self.kind.lock().unwrap().as_deref().unwrap_or("supergroup")}),
            "getChatMemberCount" => json!(12),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":ADMIN}}]),
            "sendMessage" => {
                json!({"message_id":9000,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            "editMessageText" => {
                json!({"message_id":body["message_id"],"date":AT,"chat":{"id":body["chat_id"]}})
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
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    Ok((e, api))
}
fn emoji(list: &[&str]) -> Vec<Value> {
    list.iter()
        .map(|e| json!({"type":"emoji","emoji":e}))
        .collect()
}
/// A member's reactions to `message` changing from `old` to `new`.
fn changed(
    id: i64,
    chat: i64,
    user: i64,
    message: i64,
    old: &[&str],
    new: &[&str],
    date: i64,
) -> Update {
    serde_json::from_value(sent(id, chat, user, message, old, new, date)).unwrap()
}
/// `changed`, as the platform sends it.
fn sent(
    id: i64,
    chat: i64,
    user: i64,
    message: i64,
    old: &[&str],
    new: &[&str],
    date: i64,
) -> Value {
    json!({"update_id":id,"message_reaction":{
        "chat":{"id":chat,"type":"supergroup","title":"G"},
        "message_id":message,
        "user":{"id":user,"first_name":"Member <M>"},
        "date":date,
        "old_reaction":emoji(old),
        "new_reaction":emoji(new)}})
}
/// `user` puts 👍 on message `id` of the group (update `id`).
fn press(id: i64, user: i64) -> Update {
    changed(id, CHAT, user, id, &[], &["👍"], AT)
}
async fn rule(e: &Engine, chat: i64, settings: Settings) -> Result<()> {
    e.db.put_settings(&e.scope(chat), reactlimit::MODULE, &settings)
        .await
}
fn on() -> Settings {
    Settings {
        enabled: true,
        ..Default::default()
    }
}
/// The member's counts in the group, oldest day first: `(day, reactions)`.
async fn counts(e: &Engine, chat: i64, user: i64) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query_as(&e.db.sql(
        "SELECT day,reactions FROM emoji_reaction_counts WHERE tenant=? AND chat_id=? AND user_id=? ORDER BY day",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .bind(user)
    .fetch_all(&e.db.pool)
    .await?)
}
async fn rows(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM emoji_reaction_counts WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}
async fn warnings(e: &Engine, user: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?)
}
/// The moderation log of the group, oldest first: `(action, source, seconds)`.
async fn logged(e: &Engine) -> Result<Vec<(String, String, i64)>> {
    let rows: Vec<(String, String)> = sqlx::query_as(&e.db.sql(
        "SELECT action,detail FROM moderation_log WHERE tenant=? AND chat_id=? ORDER BY created_at,id",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(action, detail)| {
            let detail: Value = serde_json::from_str(&detail).unwrap();
            (
                action,
                detail["source"].as_str().unwrap().to_owned(),
                detail["seconds"].as_i64().unwrap(),
            )
        })
        .collect())
}
async fn enqueue(e: &Engine, effects: &[Effect]) -> Result<()> {
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &uuid::Uuid::new_v4().to_string(),
        &e.tenant,
        effects,
        AT,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
/// Run the next job and say how it ended.
async fn next(e: &Engine, at: i64) -> Result<String> {
    let job = e.db.claim_job(&e.tenant, at).await?.unwrap();
    execute_job_at(e, &job, at).await?;
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
            .bind(job.id)
            .fetch_one(&e.db.pool)
            .await?,
    )
}
async fn drain(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..10 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("queue did not drain")
}
fn methods(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|e| e.method.as_str()).collect()
}
fn text(effect: &Effect) -> &str {
    effect.body["text"].as_str().unwrap()
}

#[tokio::test]
async fn nothing_is_counted_until_the_group_switches_it_on() -> Result<()> {
    let (e, api) = setup().await?;
    // Off unless switched on: nothing counted, nothing asked of the platform.
    assert!(!Settings::default().enabled);
    for id in 1..=25 {
        assert!(e.handle(&press(id, MEMBER), AT).await?.is_empty());
    }
    assert_eq!(rows(&e).await?, 0);
    assert!(api.calls("getChatMember").is_empty());
    // On: counted from now. The 25 before do not count against the member
    // (既往不咎), who has 20 more before anything happens.
    rule(&e, CHAT, on()).await?;
    for id in 26..=45 {
        assert!(e.handle(&press(id, MEMBER), AT).await?.is_empty());
    }
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(nsfw::day_key(AT), 20)]);
    // Off again: counting stops, what was counted stays.
    rule(&e, CHAT, Settings::default()).await?;
    assert!(e.handle(&press(46, MEMBER), AT).await?.is_empty());
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(nsfw::day_key(AT), 20)]);
    Ok(())
}

#[tokio::test]
async fn each_reaction_past_the_limit_is_warned_and_the_last_warning_mutes() -> Result<()> {
    let (e, api) = setup().await?;
    // As it comes: 20 a day, a warning each time past it, the third mutes
    // for an hour, the notices stay 30 seconds.
    rule(&e, CHAT, on()).await?;
    for id in 1..=20 {
        assert!(e.handle(&press(id, MEMBER), AT).await?.is_empty(), "{id}");
    }
    // The 21st: a warning, said in the group with why. Nothing is deleted
    // (the message reacted to is someone else's) and nobody is muted yet.
    let effects = e.handle(&press(21, MEMBER), AT).await?;
    assert_eq!(methods(&effects), ["sendMessage"]);
    assert_eq!(effects[0].body["chat_id"], CHAT);
    assert_eq!(
        text(&effects[0]),
        "⚠️ 用戶 <a href=\"tg://user?id=42\">Member &lt;M&gt;</a> 已被警告 (1/3)。\n原因：今日表情回應超過 20 次。"
    );
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 30);
    // The same update handled again (a retry) counts neither a reaction nor
    // a warning more.
    let again = e.handle(&press(21, MEMBER), AT).await?;
    assert!(text(&again[0]).contains("(1/3)"));
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(nsfw::day_key(AT), 21)]);
    assert_eq!(warnings(&e, MEMBER).await?, 1);
    // The 22nd, on the same message as the 21st (taken back and put on again).
    let effects = e
        .handle(&changed(22, CHAT, MEMBER, 21, &[], &["👍"], AT), AT)
        .await?;
    assert_eq!(methods(&effects), ["sendMessage"]);
    assert!(text(&effects[0]).contains("(2/3)"));
    // The 23rd is the third warning: muted, then said.
    let effects = e.handle(&press(23, MEMBER), AT).await?;
    assert_eq!(methods(&effects), ["restrictChatMember", "sendMessage"]);
    assert_eq!(effects[0].body["user_id"], MEMBER);
    assert_eq!(effects[0].body["until_date"], AT + 3600);
    assert_eq!(
        effects[0].body["_automatic_moderation"]["module"],
        reactlimit::MODULE
    );
    assert_eq!(
        effects[0].body["_automatic_moderation"]["configured"],
        "warn"
    );
    assert_eq!(
        text(&effects[1]),
        "⚠️ 用戶 <a href=\"tg://user?id=42\">Member &lt;M&gt;</a> 已被警告 (3/3)，達到上限，已禁言 60 分鐘。\n原因：今日表情回應超過 20 次。"
    );
    // The count of warnings starts over once the penalty is made.
    assert_eq!(warnings(&e, MEMBER).await?, 0);
    // Sent: the mute as the platform takes it, then the notice; nothing
    // deleted, and no right to delete asked of the bot.
    enqueue(&e, &effects).await?;
    drain(&e, AT + 1).await?;
    let muted = api.calls("restrictChatMember");
    assert_eq!(muted.len(), 1);
    assert_eq!(muted[0]["permissions"]["can_send_messages"], false);
    assert!(muted[0].get("_automatic_moderation").is_none());
    assert!(muted[0].get("_moderation_log").is_none());
    assert_eq!(api.calls("sendMessage").len(), 1);
    assert!(api.calls("deleteMessage").is_empty());
    assert!(api.calls("deleteMessages").is_empty());
    // On the moderation log: the three warnings and the mute, as the rule's.
    assert_eq!(
        logged(&e).await?,
        [
            ("warn".to_owned(), "reactlimit".to_owned(), 0),
            ("warn".to_owned(), "reactlimit".to_owned(), 0),
            ("warn".to_owned(), "reactlimit".to_owned(), 0),
            ("mute".to_owned(), "reactlimit".to_owned(), 3600),
        ]
    );
    // Whoever only reacts is on record by name, for the log and the counts.
    assert_eq!(
        e.db.user(&e.tenant, MEMBER).await?.unwrap().first_name,
        "Member <M>"
    );
    // Another member has a count of their own.
    assert!(e.handle(&press(24, 43), AT).await?.is_empty());
    assert_eq!(counts(&e, CHAT, 43).await?, [(nsfw::day_key(AT), 1)]);
    Ok(())
}

#[tokio::test]
async fn a_reaction_put_on_counts_one_and_one_taken_back_counts_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    rule(&e, CHAT, on()).await?;
    let day = nsfw::day_key(AT);
    let steps: [(&[&str], &[&str], i64); 6] = [
        // Taken back before anything was counted: nothing.
        (&["👍"], &[], 0),
        (&[], &["👍"], 1),
        // Another in its place.
        (&["👍"], &["❤"], 2),
        // One more beside it (a Premium member's).
        (&["❤"], &["❤", "🔥"], 3),
        // One of the two taken back.
        (&["❤", "🔥"], &["🔥"], 3),
        // Nothing changed.
        (&["🔥"], &["🔥"], 3),
    ];
    for (id, (old, new, total)) in steps.into_iter().enumerate() {
        let update = changed(id as i64 + 1, CHAT, MEMBER, 7, old, new, AT);
        assert!(e.handle(&update, AT).await?.is_empty());
        let expected: Vec<(i64, i64)> = if total == 0 {
            vec![]
        } else {
            vec![(day, total)]
        };
        assert_eq!(counts(&e, CHAT, MEMBER).await?, expected, "step {id}");
    }
    // A custom emoji and a paid reaction are reactions too.
    let mut update = changed(10, CHAT, MEMBER, 8, &[], &[], AT);
    update.extra.get_mut("message_reaction").unwrap()["new_reaction"] = json!([
        {"type":"custom_emoji","custom_emoji_id":"5368324170671202286"},
        {"type":"paid"}
    ]);
    assert!(e.handle(&update, AT).await?.is_empty());
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(day, 5)]);
    // An update is counted once, however often it is handled.
    assert!(e.handle(&update, AT).await?.is_empty());
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(day, 5)]);
    // What the platform tells is read as it is.
    let parsed = Reaction::parse(&update.extra["message_reaction"]).unwrap();
    assert_eq!(
        (
            parsed.chat,
            parsed.supergroup,
            parsed.message,
            parsed.user.id,
            parsed.date,
            parsed.added
        ),
        (CHAT, true, 8, MEMBER, AT, 2)
    );
    Ok(())
}

#[tokio::test]
async fn administrators_the_whitelist_bots_and_anonymous_reactions_are_left_alone() -> Result<()> {
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            ..on()
        },
    )
    .await?;
    // An administrator, however many.
    api.member(7, json!({"status":"administrator"}));
    for id in 1..=3 {
        assert!(e.handle(&press(id, 7), AT).await?.is_empty());
    }
    // The group's creator.
    for id in 4..=6 {
        assert!(e.handle(&press(id, ADMIN), AT).await?.is_empty());
    }
    // A member on the owner's whitelist: not even asked about.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![8],
            ..Default::default()
        },
    )
    .await?;
    for id in 7..=9 {
        assert!(e.handle(&press(id, 8), AT).await?.is_empty());
    }
    assert!(
        api.calls("getChatMember")
            .iter()
            .all(|call| call["user_id"] != 8)
    );
    // …unless the group unticked this rule for its list (10-10): then
    // they are counted as any member, the second past the limit of one.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![9],
            exempt_reactions: false,
            ..Default::default()
        },
    )
    .await?;
    assert!(e.handle(&press(30, 9), AT).await?.is_empty());
    assert_eq!(e.handle(&press(31, 9), AT).await?.len(), 1);
    assert_eq!(rows(&e).await?, 1);
    sqlx::query(&e.db.sql("DELETE FROM emoji_reaction_counts WHERE tenant=?"))
        .bind(&e.tenant)
        .execute(&e.db.pool)
        .await?;
    // A bot's, an anonymous administrator's (the group itself reacts), and
    // the reactions of a channel or a private chat.
    let mut bot = press(10, 50);
    bot.extra.get_mut("message_reaction").unwrap()["user"]["is_bot"] = json!(true);
    let mut anonymous = press(11, 51);
    {
        let event = bot_event(&mut anonymous);
        event.as_object_mut().unwrap().remove("user");
        event["actor_chat"] = json!({"id":CHAT,"type":"supergroup"});
    }
    let mut channel = press(12, 52);
    bot_event(&mut channel)["chat"]["type"] = json!("channel");
    let mut private = press(13, 53);
    bot_event(&mut private)["chat"] = json!({"id":53,"type":"private"});
    for update in [&bot, &anonymous, &channel, &private] {
        assert!(Reaction::parse(&update.extra["message_reaction"]).is_none());
        for _ in 0..3 {
            assert!(e.handle(update, AT).await?.is_empty());
        }
    }
    // None of them was counted.
    assert_eq!(rows(&e).await?, 0);
    // A member is: the second is past the limit of one.
    assert!(e.handle(&press(20, MEMBER), AT).await?.is_empty());
    assert_eq!(e.handle(&press(21, MEMBER), AT).await?.len(), 1);
    assert_eq!(rows(&e).await?, 1);
    Ok(())
}
/// The `message_reaction` of `update`, to change.
fn bot_event(update: &mut Update) -> &mut Value {
    update.extra.get_mut("message_reaction").unwrap()
}

#[tokio::test]
async fn a_new_day_starts_over_and_each_group_counts_on_its_own() -> Result<()> {
    let (e, _) = setup().await?;
    let two = Settings {
        daily_limit: 2,
        penalty: Penalty::Mute,
        ..on()
    };
    rule(&e, CHAT, two.clone()).await?;
    rule(&e, OTHER, two).await?;
    // The host's day (Asia/Taipei unless set): AT is 16:00 there, so the day
    // ends eight hours on.
    let (today, tomorrow) = (nsfw::day_key(AT), nsfw::day_key(AT + 8 * 3600));
    assert_eq!(nsfw::day_key(AT + 8 * 3600 - 1), today);
    assert_ne!(today, tomorrow);
    let at = |id: i64, chat: i64, date: i64| changed(id, chat, MEMBER, id, &[], &["👍"], date);
    assert!(e.handle(&at(1, CHAT, AT), AT).await?.is_empty());
    assert!(
        e.handle(&at(2, CHAT, AT + 8 * 3600 - 1), AT + 8 * 3600 - 1)
            .await?
            .is_empty()
    );
    // The third of the day would be punished; the first of the next is not.
    let midnight = AT + 8 * 3600;
    assert!(e.handle(&at(3, CHAT, midnight), midnight).await?.is_empty());
    assert!(e.handle(&at(4, CHAT, midnight), midnight).await?.is_empty());
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(today, 2), (tomorrow, 2)]);
    assert_eq!(
        methods(&e.handle(&at(5, CHAT, midnight), midnight).await?),
        ["restrictChatMember", "sendMessage"]
    );
    // The other group has counted nothing of all this.
    assert!(
        e.handle(&at(6, OTHER, midnight), midnight)
            .await?
            .is_empty()
    );
    assert_eq!(counts(&e, OTHER, MEMBER).await?, [(tomorrow, 1)]);
    // What the group's page says of the day.
    assert_eq!(
        reactlimit::today(&e.db, &e.scope(CHAT), 2, midnight).await?,
        Today {
            members: 1,
            most: 3,
            over: 1
        }
    );
    assert_eq!(
        reactlimit::today(&e.db, &e.scope(OTHER), 2, midnight).await?,
        Today {
            members: 1,
            most: 1,
            over: 0
        }
    );
    assert_eq!(
        reactlimit::today(&e.db, &e.scope(CHAT), 2, midnight + 86400).await?,
        Today::default()
    );
    Ok(())
}

#[tokio::test]
async fn a_mute_a_kick_or_a_ban_acts_on_the_member_and_tells_the_group() -> Result<()> {
    for (penalty, expected, said, action) in [
        (
            Penalty::Mute,
            vec!["restrictChatMember", "sendMessage"],
            "已禁言 10 分鐘。",
            "mute",
        ),
        (
            Penalty::Kick,
            vec!["banChatMember", "unbanChatMember", "sendMessage"],
            "已踢出。",
            "kick",
        ),
        (
            Penalty::Ban,
            vec!["banChatMember", "sendMessage"],
            "已踢出並封禁。",
            "ban",
        ),
    ] {
        let (e, api) = setup().await?;
        rule(
            &e,
            CHAT,
            Settings {
                daily_limit: 1,
                penalty: penalty.clone(),
                mute_seconds: 600,
                notice_after: 0,
                ..on()
            },
        )
        .await?;
        assert!(e.handle(&press(1, MEMBER), AT).await?.is_empty());
        let effects = e.handle(&press(2, MEMBER), AT).await?;
        assert_eq!(methods(&effects), expected, "{penalty:?}");
        let notice = effects.last().unwrap();
        assert_eq!(
            text(notice),
            format!(
                "🚫 用戶 <a href=\"tg://user?id=42\">Member &lt;M&gt;</a> 今日表情回應超過 1 次，{said}"
            )
        );
        // 0 keeps the notice.
        assert!(notice.body.get("_after_send").is_none());
        // No warning is counted for a penalty that is not one.
        assert_eq!(warnings(&e, MEMBER).await?, 0);
        enqueue(&e, &effects).await?;
        drain(&e, AT + 1).await?;
        assert!(api.calls("deleteMessage").is_empty());
        assert_eq!(api.calls("sendMessage").len(), 1);
        match penalty {
            Penalty::Mute => {
                assert_eq!(api.calls("restrictChatMember")[0]["until_date"], AT + 600)
            }
            Penalty::Kick => {
                assert_eq!(api.calls("banChatMember").len(), 1);
                assert_eq!(api.calls("unbanChatMember")[0]["only_if_banned"], true);
            }
            _ => {
                assert_eq!(api.calls("banChatMember").len(), 1);
                assert!(api.calls("unbanChatMember").is_empty());
            }
        }
        assert_eq!(
            logged(&e).await?,
            [(
                action.to_owned(),
                "reactlimit".to_owned(),
                if penalty == Penalty::Mute { 600 } else { 0 }
            )]
        );
        // Each one more is punished again.
        assert_eq!(
            methods(&e.handle(&press(3, MEMBER), AT + 2).await?),
            expected
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_changed_rule_a_protected_member_or_a_late_send_cancels_the_penalty_and_its_notice()
-> Result<()> {
    for case in 0..6 {
        let (e, api) = setup().await?;
        let settings = Settings {
            daily_limit: 1,
            penalty: Penalty::Ban,
            ..on()
        };
        rule(&e, CHAT, settings.clone()).await?;
        e.handle(&press(1, MEMBER), AT).await?;
        enqueue(&e, &e.handle(&press(2, MEMBER), AT).await?).await?;
        match case {
            0 => rule(&e, CHAT, Settings::default()).await?,
            // The same values stored again: a new revision.
            1 => rule(&e, CHAT, settings).await?,
            // Made an administrator since.
            2 => api.member(MEMBER, json!({"status":"administrator"})),
            // The bot may no longer restrict members.
            3 => api.member(
                BOT,
                json!({"status":"administrator","can_delete_messages":true}),
            ),
            // Five minutes after the reaction.
            4 => {}
            _ => *api.unavailable.lock().unwrap() = true,
        }
        assert_eq!(
            next(&e, if case == 4 { AT + 301 } else { AT + 1 }).await?,
            "cancelled",
            "case {case}"
        );
        // The notice goes with the ban it would have told of.
        assert!(e.db.claim_job(&e.tenant, AT + 2).await?.is_none());
        assert!(api.calls("banChatMember").is_empty());
        assert!(api.calls("sendMessage").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn a_basic_group_cannot_mute_and_does_what_it_can() -> Result<()> {
    let basic = |id: i64| {
        let mut update = press(id, MEMBER);
        bot_event(&mut update)["chat"]["type"] = json!("group");
        update
    };
    // A mute: nothing can be done there, and nothing is said.
    let (e, api) = setup().await?;
    *api.kind.lock().unwrap() = Some("group".into());
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            penalty: Penalty::Mute,
            ..on()
        },
    )
    .await?;
    e.handle(&basic(1), AT).await?;
    assert!(e.handle(&basic(2), AT).await?.is_empty());
    // Warnings that end in a mute: the warning is all there is, and the
    // count starts over at the limit.
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            warn_limit: 2,
            ..on()
        },
    )
    .await?;
    let first = e.handle(&basic(3), AT).await?;
    assert_eq!(methods(&first), ["sendMessage"]);
    assert!(text(&first[0]).contains("(1/2)。"));
    let second = e.handle(&basic(4), AT).await?;
    assert_eq!(methods(&second), ["sendMessage"]);
    assert!(text(&second[0]).contains("(2/2)。"), "{}", text(&second[0]));
    assert_eq!(warnings(&e, MEMBER).await?, 0);
    // A kick is made there as anywhere.
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            penalty: Penalty::Kick,
            ..on()
        },
    )
    .await?;
    let effects = e.handle(&basic(5), AT).await?;
    assert_eq!(
        methods(&effects),
        ["banChatMember", "unbanChatMember", "sendMessage"]
    );
    enqueue(&e, &effects).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("banChatMember").len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_reaction_goes_through_the_inbox_in_its_groups_lane() -> Result<()> {
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            penalty: Penalty::Mute,
            ..on()
        },
    )
    .await?;
    // Handled at the time it is: the reactions are made now.
    let now = gouer::db::now();
    // As the platform sends them: every one is archived, and those of an
    // enabled group are queued, in that group's lane (a group's reactions
    // and messages keep their order).
    // Bot identities are unique across tenants and the Postgres test database
    // persists, so the inbox source gets a fresh one each run.
    let source = (u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into()?)
        % 4_000_000_000_000_000
        + 1) as i64;
    gouer::ingress::bind_bot(&e.db, &e.tenant, source).await?;
    let listed = Access::restricted([CHAT], std::iter::empty::<i64>())?;
    let batch = json!([
        sent(1, CHAT, MEMBER, 1, &[], &["👍"], now),
        sent(2, CHAT, MEMBER, 2, &[], &["👍"], now),
        sent(3, OTHER, MEMBER, 3, &[], &["👍"], now),
    ]);
    let stored =
        gouer::ingress::store_batch(&e.db, &e.tenant, &batch, now * 1000, Some(&listed)).await?;
    assert_eq!(stored, 3);
    let archived: Vec<(i64, String)> =
        sqlx::query_as(&e.db.sql(
            "SELECT update_id,disposition FROM update_archive WHERE tenant=? ORDER BY update_id",
        ))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    assert_eq!(
        archived,
        [
            (1, "pending".to_owned()),
            (2, "pending".to_owned()),
            (3, "quarantined".to_owned())
        ]
    );
    let lanes: Vec<(i64, i64)> = sqlx::query_as(
        &e.db
            .sql("SELECT update_id,lane FROM inbox WHERE tenant=? ORDER BY update_id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(lanes, [(1, CHAT), (2, CHAT)]);
    assert_eq!(
        runtime::lane_of(&changed(1, CHAT, MEMBER, 1, &[], &["👍"], now)),
        CHAT
    );
    let processed = runtime::process_pending(
        &e,
        &tokio::sync::Notify::new(),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await?;
    assert_eq!(processed, 2);
    let states: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM inbox WHERE tenant=? ORDER BY update_id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(states, ["done", "done"]);
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(nsfw::day_key(now), 2)]);
    drain(&e, now + 1).await?;
    assert_eq!(api.calls("restrictChatMember").len(), 1);
    assert_eq!(api.calls("sendMessage").len(), 1);
    // The bot asks the platform for reactions: without it none ever arrives.
    let polling = include_str!("../src/runtime.rs");
    let asked = polling
        .lines()
        .find(|line| line.contains("\"getUpdates\"") && line.contains("allowed_updates"))
        .expect("the polling request");
    assert!(asked.contains("\"message_reaction\""));
    Ok(())
}

#[test]
fn reactions_are_taken_from_enabled_groups_only() -> Result<()> {
    let event = |chat: i64, kind: &str| {
        json!({"update_id":1,"message_reaction":{"chat":{"id":chat,"type":kind},"message_id":5,
            "user":{"id":MEMBER,"first_name":"M"},"date":AT,
            "old_reaction":[],"new_reaction":[{"type":"emoji","emoji":"👍"}]}})
    };
    let listed = Access::restricted([CHAT], [MEMBER])?;
    assert!(listed.update(&event(CHAT, "supergroup")));
    assert!(listed.update(&event(CHAT, "group")));
    // Another group, a channel, and a private chat (a listed member's too).
    assert!(!listed.update(&event(OTHER, "supergroup")));
    assert!(!listed.update(&event(CHAT, "channel")));
    assert!(!listed.update(&event(MEMBER, "private")));
    let managed = Access::managed();
    assert!(managed.update(&event(OTHER, "supergroup")));
    assert!(!managed.update(&event(MEMBER, "private")));
    assert!(!managed.update(&event(OTHER, "channel")));
    Ok(())
}

#[tokio::test]
async fn counts_past_a_month_are_cleared() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    for (update, days) in [(1, 0), (2, 1), (3, 30), (4, 31), (5, 32), (6, 60)] {
        let at = AT - days * 86400;
        let (total, fresh) =
            reactlimit::count(&e.db, &scope, MEMBER, nsfw::day_key(at), 3, update, at).await?;
        assert_eq!((total, fresh), (3, true));
    }
    // The member's first count of a day is said once.
    assert_eq!(
        reactlimit::count(&e.db, &scope, MEMBER, nsfw::day_key(AT), 2, 7, AT).await?,
        (5, false)
    );
    // Another bot's counts are not this one's to clear.
    let other = gouer::model::Scope {
        tenant: format!("{}x", e.tenant),
        chat: CHAT,
    };
    reactlimit::count(
        &e.db,
        &other,
        MEMBER,
        nsfw::day_key(AT - 60 * 86400),
        1,
        1,
        AT,
    )
    .await?;
    assert_eq!(reactlimit::prune(&e.db, &e.tenant, AT).await?, 2);
    assert_eq!(
        counts(&e, CHAT, MEMBER).await?,
        [
            (nsfw::day_key(AT - 31 * 86400), 3),
            (nsfw::day_key(AT - 30 * 86400), 3),
            (nsfw::day_key(AT - 86400), 3),
            (nsfw::day_key(AT), 5),
        ]
    );
    assert_eq!(reactlimit::prune(&e.db, &e.tenant, AT).await?, 0);
    let kept: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM emoji_reaction_counts WHERE tenant=?"),
    )
    .bind(&other.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(kept, 1);
    Ok(())
}

// ---- the anti-spam page ----------------------------------------------------

/// A click of the group's creator on a private menu.
fn click(data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":900,"callback_query":{"id":"cb","data":data,
        "from":{"id":ADMIN,"first_name":"Admin"},
        "message":{"message_id":11,"date":AT,"chat":{"id":ADMIN,"type":"private"},
            "from":{"id":BOT,"is_bot":true},"text":"Previous menu"}}}),
    )
    .unwrap()
}
/// What the creator types in the private chat.
fn typed(text: &str) -> Update {
    serde_json::from_value(json!({"update_id":901,"message":{"message_id":12,"date":AT,
        "chat":{"id":ADMIN,"type":"private"},"from":{"id":ADMIN,"first_name":"Admin"},
        "text":text}}))
    .unwrap()
}
/// The page `data` opens: its text and its buttons as `(label, callback)`.
async fn page(e: &Engine, data: &str) -> Result<(String, Vec<(String, String)>)> {
    let effects = e.handle(&click(data), AT).await?;
    let menu = effects
        .iter()
        .find(|effect| effect.body.get("reply_markup").is_some())
        .expect("a page");
    let buttons = menu.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .map(|button| {
            (
                button["text"].as_str().unwrap().to_owned(),
                button["callback_data"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect();
    Ok((text(menu).to_owned(), buttons))
}
/// How many buttons each row of the page `data` opens holds.
async fn widths(e: &Engine, data: &str) -> Result<Vec<usize>> {
    let effects = e.handle(&click(data), AT).await?;
    let menu = effects
        .iter()
        .find(|effect| effect.body.get("reply_markup").is_some())
        .expect("a page");
    Ok(menu.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_array().unwrap().len())
        .collect())
}
async fn stored(e: &Engine) -> Result<Settings> {
    Ok(serde_json::from_value(
        settings::current(&e.db, &e.scope(CHAT), reactlimit::MODULE).await?,
    )?)
}
/// The engine with the group bound to its creator, who operates the bot.
async fn managed() -> Result<(Engine, Arc<Api>)> {
    let (e, api) = setup().await?;
    e.bind(CHAT, ADMIN).await?;
    Ok((e, api))
}

#[tokio::test]
async fn the_anti_spam_page_switches_it_and_its_own_page_sets_it() -> Result<()> {
    let (e, api) = managed().await?;
    let spam = format!("m:{CHAT}:spam");
    let own = format!("m:{CHAT}:spam:react");
    // On the anti-spam page: its line, its switch and the way to its page.
    let (shown, buttons) = page(&e, &spam).await?;
    assert!(shown.contains("表情回應上限: ❌ 關閉"), "{shown}");
    let switch = format!("f:{CHAT}:reactlimit:enabled:@spam");
    assert!(buttons.contains(&("❌ 限制表情回應".to_owned(), switch.clone())));
    assert!(
        buttons
            .iter()
            .any(|(label, data)| label.contains("表情回應設定") && *data == own)
    );
    // Switched on there, while the bot may restrict members.
    e.handle(&click(&switch), AT).await?;
    assert!(stored(&e).await?.enabled);
    let (shown, buttons) = page(&e, &spam).await?;
    assert!(
        shown.contains("表情回應上限: ✅ 每人每日 20 次 · 警告3次後禁言 60 分鐘"),
        "{shown}"
    );
    assert!(buttons.contains(&("✅ 限制表情回應".to_owned(), switch.clone())));
    // Its own page: what is set, today's counts, and every setting.
    let (shown, buttons) = page(&e, &own).await?;
    for line in [
        "反垃圾 · 表情回應上限",
        "每再按一次就處罰一次",
        "管理員與白名單用戶不計",
        "（Asia/Taipei）",
        "開啟前按的不算",
        "狀態: ✅ 開啟",
        "每人每日上限: 20 次",
        "懲罰: 警告3次後禁言 60 分鐘",
        "⚠️ Telegram 允許被禁言的人繼續按表情：要擋住請選「踢出」或「踢出＋封禁」。",
        "提醒自動刪除: 30秒",
        "今日已計數 0 人，最多的一位 0 次，超過上限 0 人。",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    let here = "@spam/react";
    let data = |rest: &str| format!("{rest}:{here}");
    for (label, callback) in [
        (
            "✅ 開啟",
            data(&format!("s:{CHAT}:reactlimit:enabled:true")),
        ),
        ("關閉", data(&format!("s:{CHAT}:reactlimit:enabled:false"))),
        ("10", data(&format!("p:{CHAT}:reactlimit:daily_limit:10"))),
        (
            "✅ 20",
            data(&format!("p:{CHAT}:reactlimit:daily_limit:20")),
        ),
        ("50", data(&format!("p:{CHAT}:reactlimit:daily_limit:50"))),
        (
            "✅ 警告",
            data(&format!("s:{CHAT}:reactlimit:penalty:warn")),
        ),
        ("禁言", data(&format!("s:{CHAT}:reactlimit:penalty:mute"))),
        ("踢出", data(&format!("s:{CHAT}:reactlimit:penalty:kick"))),
        (
            "踢出＋封禁",
            data(&format!("s:{CHAT}:reactlimit:penalty:ban")),
        ),
        ("✅ 3", data(&format!("p:{CHAT}:reactlimit:warn_limit:3"))),
        (
            "✅ 禁言",
            data(&format!("s:{CHAT}:reactlimit:warn_action:mute")),
        ),
        (
            "✅ 30秒",
            data(&format!("p:{CHAT}:reactlimit:notice_after:30")),
        ),
        (
            "5分鐘",
            data(&format!("p:{CHAT}:reactlimit:notice_after:300")),
        ),
    ] {
        assert!(
            buttons.contains(&(label.to_owned(), callback.clone())),
            "{label} {callback}\n{buttons:?}"
        );
    }
    // The headings read the value now; the custom limit and the mute's
    // length are typed.
    assert!(
        buttons
            .iter()
            .any(|(label, _)| label == "每人每日上限：20 次 ⬇️")
    );
    assert!(buttons.iter().any(|(label, data)| {
        label.contains("自訂") && *data == format!("f:{CHAT}:reactlimit:daily_limit:{here}")
    }));
    assert!(buttons.iter().any(|(label, data)| {
        label.contains("設定禁言時長")
            && *data == format!("f:{CHAT}:reactlimit:mute_seconds:{here}")
    }));
    // No 僅刪除: a reaction is no message to remove.
    assert!(buttons.iter().all(|(label, data)| {
        !label.contains("僅刪除") && !data.contains("penalty:delete") && data.len() <= 64
    }));
    // Row by row: the switch; the limit's caption, then three presets and
    // ✏️ (four to the row: five were cut short on a phone); the penalty's
    // caption and its choices as on every rule's page (the five warning
    // counts are single digits); the notices' caption and its two rows; back.
    assert_eq!(
        widths(&e, &own).await?,
        [3, 1, 4, 1, 2, 2, 1, 5, 1, 3, 1, 1, 3, 2, 1]
    );
    // Back to the anti-spam page.
    assert_eq!(
        buttons.last().unwrap(),
        &("⏮ 返回".to_owned(), spam.clone())
    );
    // A preset, a choice, and the page stays its own.
    e.handle(
        &click(&data(&format!("p:{CHAT}:reactlimit:daily_limit:50"))),
        AT,
    )
    .await?;
    e.handle(
        &click(&data(&format!("s:{CHAT}:reactlimit:penalty:mute"))),
        AT,
    )
    .await?;
    e.handle(
        &click(&data(&format!("p:{CHAT}:reactlimit:notice_after:0"))),
        AT,
    )
    .await?;
    let now = stored(&e).await?;
    assert_eq!(
        (now.daily_limit, now.penalty.clone(), now.notice_after),
        (50, Penalty::Mute, 0)
    );
    let (shown, _) = page(&e, &own).await?;
    for line in [
        "每人每日上限: 50 次",
        "懲罰: 禁言 60 分鐘",
        "提醒自動刪除: 否",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    // The page says a mute does not stop reactions for as long as a mute is
    // the most the penalty comes to; with a kick or a ban there is nothing
    // to warn of.
    let warned = "Telegram 允許被禁言的人繼續按表情";
    assert!(shown.contains(warned), "{shown}");
    for (clicks, says) in [
        (vec!["penalty:kick"], false),
        (vec!["penalty:ban"], false),
        (vec!["penalty:warn", "warn_action:kick"], false),
        (vec!["warn_action:ban"], false),
        (vec!["warn_action:mute"], true),
        (vec!["penalty:mute"], true),
    ] {
        for choice in &clicks {
            e.handle(&click(&data(&format!("s:{CHAT}:reactlimit:{choice}"))), AT)
                .await?;
        }
        let (shown, _) = page(&e, &own).await?;
        assert_eq!(shown.contains(warned), says, "{clicks:?}\n{shown}");
    }
    // Back as it was set above.
    assert_eq!(stored(&e).await?, now);
    // A limit of one's own: asked for, typed, and shown ticked beside the presets.
    let effects = e
        .handle(
            &click(&format!("f:{CHAT}:reactlimit:daily_limit:{here}")),
            AT,
        )
        .await?;
    let prompt = effects
        .iter()
        .find(|effect| effect.body.get("reply_markup").is_some())
        .expect("a prompt");
    assert!(
        text(prompt).contains("每人每日表情回應上限（1-1000）"),
        "{}",
        text(prompt)
    );
    e.handle(&typed("45"), AT).await?;
    assert_eq!(stored(&e).await?.daily_limit, 45);
    let (_, buttons) = page(&e, &own).await?;
    assert!(buttons.iter().any(|(label, _)| label == "✅ ✏️ 45"));
    assert!(
        buttons
            .iter()
            .any(|(label, _)| label == "每人每日上限：45 次 ⬇️")
    );
    // Out of range, or 僅刪除 asked for by an old button: refused, nothing changes.
    for refused in [
        format!("p:{CHAT}:reactlimit:daily_limit:0"),
        format!("p:{CHAT}:reactlimit:daily_limit:1001"),
        format!("s:{CHAT}:reactlimit:penalty:delete"),
    ] {
        assert!(e.handle(&click(&refused), AT).await.is_err(), "{refused}");
    }
    assert_eq!(stored(&e).await?, now_with(&now, 45));
    // The module's own address opens the same page (an older button, a
    // prompt cancelled).
    let (direct, _) = page(&e, &format!("m:{CHAT}:reactlimit")).await?;
    assert!(direct.contains("反垃圾 · 表情回應上限"));
    // The whitelist's page has the rule among those it passes its members
    // by, ticked as it starts.
    let (whitelist, buttons) = page(&e, &format!("m:{CHAT}:spam:wl")).await?;
    assert!(whitelist.contains("下面打勾的規則不罰他"), "{whitelist}");
    assert!(
        buttons
            .iter()
            .any(|(label, _)| label.contains("✅ 表情回應上限")),
        "{buttons:?}"
    );
    // Switching it on needs the bot's right to restrict members; off, and
    // everything else, does not.
    e.handle(
        &click(&data(&format!("s:{CHAT}:reactlimit:enabled:false"))),
        AT,
    )
    .await?;
    assert!(!stored(&e).await?.enabled);
    api.member(
        BOT,
        json!({"status":"administrator","can_delete_messages":true}),
    );
    let effects = e.handle(&click(&switch), AT).await?;
    assert!(!stored(&e).await?.enabled);
    assert!(
        effects.iter().any(|effect| effect.body["text"]
            .as_str()
            .is_some_and(|t| t.contains("缺少執行權限"))),
        "{effects:?}"
    );
    e.handle(
        &click(&data(&format!("p:{CHAT}:reactlimit:daily_limit:30"))),
        AT,
    )
    .await?;
    assert_eq!(stored(&e).await?.daily_limit, 30);
    Ok(())
}
/// `settings` with another daily limit.
fn now_with(settings: &Settings, daily_limit: i64) -> Settings {
    Settings {
        daily_limit,
        ..settings.clone()
    }
}

#[test]
fn the_settings_keep_to_what_a_reaction_allows() {
    let ok = Settings::default();
    assert!(ok.validate().is_ok());
    assert_eq!(
        (
            ok.enabled,
            ok.daily_limit,
            ok.penalty.clone(),
            ok.warn_limit
        ),
        (false, 20, Penalty::Warn, 3)
    );
    assert_eq!(
        (ok.warn_action.clone(), ok.mute_seconds, ok.notice_after),
        (Penalty::Mute, 3600, 30)
    );
    for wrong in [
        Settings {
            daily_limit: 0,
            ..ok.clone()
        },
        Settings {
            daily_limit: reactlimit::MAX_DAILY_LIMIT + 1,
            ..ok.clone()
        },
        Settings {
            penalty: Penalty::Delete,
            ..ok.clone()
        },
        Settings {
            warn_action: Penalty::Delete,
            ..ok.clone()
        },
        Settings {
            warn_action: Penalty::Warn,
            ..ok.clone()
        },
        Settings {
            warn_limit: 0,
            ..ok.clone()
        },
        Settings {
            mute_seconds: 59,
            ..ok.clone()
        },
    ] {
        assert!(wrong.validate().is_err(), "{wrong:?}");
    }
    // Settings stored before a field existed read as the defaults.
    let old: Settings = serde_json::from_value(json!({"enabled":true})).unwrap();
    assert_eq!(old, on());
}

// ---- a mute does not stop reactions -----------------------------------------

/// The platform's record of a member who cannot post until `until`.
fn silenced(until: i64) -> Value {
    json!({"status":"restricted","can_send_messages":false,"until_date":until})
}
/// The record the bot keeps of the member is dropped, as it is when the
/// platform tells of a change of theirs (a `chat_member` update).
fn told_of_the_change(e: &Engine, api: &Api, record: Value) {
    api.member(MEMBER, record);
    e.lookups.forget(CHAT, MEMBER);
}

#[tokio::test]
async fn someone_muted_already_is_not_muted_or_warned_again_for_each_reaction() -> Result<()> {
    let day = nsfw::day_key(AT);
    // The platform lets a muted member go on reacting. Muted once, they are
    // not muted again, and nothing more is said, however many follow.
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            penalty: Penalty::Mute,
            ..on()
        },
    )
    .await?;
    e.handle(&press(1, MEMBER), AT).await?;
    assert_eq!(
        methods(&e.handle(&press(2, MEMBER), AT).await?),
        ["restrictChatMember", "sendMessage"]
    );
    told_of_the_change(&e, &api, silenced(AT + 3600));
    for id in 3..=6 {
        assert!(
            e.handle(&press(id, MEMBER), AT + 10).await?.is_empty(),
            "{id}"
        );
    }
    // Every one of them is still counted, for the page and the queries.
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(day, 6)]);
    // The mute over (the platform says so, or its time has passed in a
    // record not yet replaced): punished again.
    told_of_the_change(&e, &api, silenced(AT + 5));
    assert_eq!(
        methods(&e.handle(&press(7, MEMBER), AT + 10).await?),
        ["restrictChatMember", "sendMessage"]
    );
    told_of_the_change(&e, &api, json!({"status":"member"}));
    assert_eq!(e.handle(&press(8, MEMBER), AT + 20).await?.len(), 2);
    // Kept from sending media only: not muted.
    told_of_the_change(
        &e,
        &api,
        json!({"status":"restricted","can_send_messages":true,"until_date":AT + 3600}),
    );
    assert_eq!(e.handle(&press(9, MEMBER), AT + 30).await?.len(), 2);

    // Warnings that end in a mute: no warning more for someone muted.
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            ..on()
        },
    )
    .await?;
    e.handle(&press(1, MEMBER), AT).await?;
    assert_eq!(e.handle(&press(2, MEMBER), AT).await?.len(), 1);
    assert_eq!(warnings(&e, MEMBER).await?, 1);
    told_of_the_change(&e, &api, silenced(0));
    for id in 3..=6 {
        assert!(
            e.handle(&press(id, MEMBER), AT + 10).await?.is_empty(),
            "{id}"
        );
    }
    assert_eq!(warnings(&e, MEMBER).await?, 1);
    assert_eq!(counts(&e, CHAT, MEMBER).await?, [(day, 6)]);

    // Warnings that end in a kick go on: the kick is what stops them.
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            warn_limit: 2,
            warn_action: Penalty::Kick,
            ..on()
        },
    )
    .await?;
    e.handle(&press(1, MEMBER), AT).await?;
    told_of_the_change(&e, &api, silenced(AT + 3600));
    assert_eq!(
        methods(&e.handle(&press(2, MEMBER), AT).await?),
        ["sendMessage"]
    );
    assert_eq!(
        methods(&e.handle(&press(3, MEMBER), AT).await?),
        ["banChatMember", "unbanChatMember", "sendMessage"]
    );
    // And a kick or a ban outright is made, muted or not.
    for penalty in [Penalty::Kick, Penalty::Ban] {
        let (e, api) = setup().await?;
        rule(
            &e,
            CHAT,
            Settings {
                daily_limit: 1,
                penalty,
                ..on()
            },
        )
        .await?;
        e.handle(&press(1, MEMBER), AT).await?;
        told_of_the_change(&e, &api, silenced(AT + 3600));
        let effects = e.handle(&press(2, MEMBER), AT).await?;
        assert_eq!(effects[0].method, "banChatMember");
        enqueue(&e, &effects).await?;
        drain(&e, AT + 1).await?;
        assert_eq!(api.calls("banChatMember").len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn a_mute_queued_for_someone_muted_meanwhile_is_dropped_with_its_notice() -> Result<()> {
    // The rule saw a member who could post (its record of them was a little
    // old) and queued the mute; by the time it is sent the platform says they
    // are muted, for less time than this mute would give them.
    let (e, api) = setup().await?;
    rule(
        &e,
        CHAT,
        Settings {
            daily_limit: 1,
            penalty: Penalty::Mute,
            ..on()
        },
    )
    .await?;
    e.handle(&press(1, MEMBER), AT).await?;
    enqueue(&e, &e.handle(&press(2, MEMBER), AT).await?).await?;
    api.member(MEMBER, silenced(AT + 600));
    assert_eq!(next(&e, AT + 1).await?, "cancelled");
    assert!(e.db.claim_job(&e.tenant, AT + 2).await?.is_none());
    assert!(api.calls("restrictChatMember").is_empty());
    assert!(api.calls("sendMessage").is_empty());

    // The rules about a message are as they were: theirs lengthens a mute
    // that would end sooner (the message is removed either way).
    let (e, api) = setup().await?;
    api.member(
        BOT,
        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}),
    );
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &gouer::moderation::rules::SpamSettings {
            enabled: true,
            links: true,
            penalty: Penalty::Mute,
            ..Default::default()
        },
    )
    .await?;
    let link: Update = serde_json::from_value(json!({"update_id":50,"message":{
        "message_id":50,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":MEMBER,"first_name":"Member"},"text":"spam https://example.test"}}))?;
    enqueue(&e, &e.handle(&link, AT).await?).await?;
    api.member(MEMBER, silenced(AT + 600));
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("deleteMessage").len(), 1);
    assert_eq!(api.calls("restrictChatMember")[0]["until_date"], AT + 3600);
    Ok(())
}

#[test]
fn what_counts_as_muted_and_which_policies_end_in_a_mute() {
    let at = AT;
    for (record, expected) in [
        (json!({"status":"member"}), false),
        (json!({"status":"left"}), false),
        (json!({"status":"administrator"}), false),
        (silenced(0), true),
        (silenced(at + 1), true),
        (silenced(at), false),
        (silenced(at - 1), false),
        // No date told: for good.
        (
            json!({"status":"restricted","can_send_messages":false}),
            true,
        ),
        (
            json!({"status":"restricted","can_send_messages":true,"until_date":0}),
            false,
        ),
    ] {
        assert_eq!(reactlimit::muted(&record, at), expected, "{record}");
    }
    let policy = |penalty: Penalty, warn_action: Penalty| Settings {
        penalty,
        warn_action,
        ..on()
    };
    for (settings, expected) in [
        (policy(Penalty::Mute, Penalty::Mute), true),
        (policy(Penalty::Mute, Penalty::Ban), true),
        (policy(Penalty::Warn, Penalty::Mute), true),
        (policy(Penalty::Warn, Penalty::Kick), false),
        (policy(Penalty::Warn, Penalty::Ban), false),
        (policy(Penalty::Kick, Penalty::Mute), false),
        (policy(Penalty::Ban, Penalty::Mute), false),
    ] {
        assert_eq!(settings.ends_in_mute(), expected, "{settings:?}");
    }
}
