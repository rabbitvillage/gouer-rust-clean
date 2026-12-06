//! 警告管理與處置權限名單 (09-28 使用者逐項核對): 撤销警告 takes one warning
//! back, 警告次数 tells a count (administrators anyone's, members their own),
//! every action goes on a moderation log kept 90 days that administrators
//! read in the private panel, and the owner's moderator list lets members who
//! are not administrators use the reply words 警告, 封, 解, 咬他 and 撤销警告,
//! never on administrators or on one another.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        groupcmds, settings,
    },
    db::Database,
    model::{Effect, Message, Update, User},
    moderation::{
        ai::ServiceConfig,
        moderators,
        modlog::{self, Entry},
        rules::{CleanupSettings, LinkBlockSettings, WarnSettings},
        warnings,
    },
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1_001_000_000_001;
const OTHER_CHAT: i64 = -1_001_000_000_002;
const AT: i64 = 1_800_000_000;
const DAY: i64 = 86400;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
/// An administrator who may only delete messages.
const HELPER: i64 = 3;
/// Two members on the moderator list.
const MOD: i64 = 5;
const MOD2: i64 = 6;
const MEMBER: i64 = 42;
const OTHER: i64 = 43;
const BOT: i64 = 99;
/// A member whose ban the platform refuses.
const REFUSED: i64 = 47;
const LISTED_TARGET: &str = "不能對處置權限名單裡的成員執行此操作。";

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    members: Mutex<HashMap<i64, Value>>,
}
impl Api {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, body)| body.clone())
            .collect()
    }
    fn set(&self, user: i64, record: Value) {
        self.members.lock().unwrap().insert(user, record);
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
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap_or(0);
                if let Some(record) = self.members.lock().unwrap().get(&user) {
                    return Ok(record.clone());
                }
                match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | BOT => json!({"status":"administrator","user":{"id":user},
                        "can_restrict_members":true,"can_delete_messages":true}),
                    user => json!({"status":"member","user":{"id":user}}),
                }
            }
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"Group",
                "permissions":{"can_send_messages":true}}),
            "banChatMember" if body["user_id"] == REFUSED => {
                return Err(ApiError::Rejected {
                    code: 400,
                    retry_after: None,
                });
            }
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":body["chat_id"]}}),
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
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
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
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
        "warn",
        &WarnSettings {
            enabled: true,
            bite: true,
            revoke: true,
            count: true,
            ..Default::default()
        },
    )
    .await?;
    for (id, name, username) in NAMED {
        e.db.save_user(
            &e.tenant,
            &User {
                id,
                first_name: name.into(),
                username: username.into(),
                ..Default::default()
            },
        )
        .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// The members this test knows by name.
const NAMED: [(i64, &str, &str); 4] = [
    (MOD, "Mod", "mod_one"),
    (MOD2, "Mod2", "mod_two"),
    (MEMBER, "Member", "member_one"),
    (OTHER, "Other", "other_one"),
];
fn from(id: i64) -> Value {
    match NAMED.iter().find(|(known, _, _)| *known == id) {
        Some((_, name, username)) => json!({"id":id,"first_name":name,"username":username}),
        None => json!({"id":id,"first_name":format!("U{id}")}),
    }
}
/// A group message, replying to `target`'s message when there is one.
fn group(id: i64, sender: i64, text: &str, target: Option<i64>) -> Update {
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"Group"},"from":from(sender),"text":text});
    if let Some(target) = target {
        message["reply_to_message"] = json!({"message_id":50,"date":AT-1,
            "chat":{"id":CHAT,"type":"supergroup","title":"Group"},"from":from(target),"text":"hi"});
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn reply(id: i64, sender: i64, text: &str, target: i64) -> Update {
    group(id, sender, text, Some(target))
}
/// A reply to a channel identity's post.
fn reply_to_channel(id: i64, sender: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":from(sender),"text":text,
        "reply_to_message":{"message_id":51,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},
            "from":{"id":136_817_688,"first_name":"Channel"},
            "sender_chat":{"id":-1_002_222_333_444_i64,"type":"channel","title":"News"},"text":"post"}}}))
    .unwrap()
}
/// A group message with `field` added (sender_chat, entities).
fn with(update: Update, field: &str, value: Value) -> Update {
    let mut raw = serde_json::to_value(update).unwrap();
    raw["message"][field] = value;
    serde_json::from_value(raw).unwrap()
}
fn anonymous(id: i64, text: &str, target: Option<i64>) -> Update {
    with(
        group(id, 1_087_968_824, text, target),
        "sender_chat",
        json!({"id":CHAT,"type":"supergroup","title":"Group"}),
    )
}
fn click(id: i64, sender: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("c{id}"),
        "from":from(sender),"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":sender,"type":"private"},
            "from":{"id":BOT,"is_bot":true},"text":"menu"}}}),
    )
    .unwrap()
}
fn private(id: i64, sender: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":sender,"type":"private"},"from":from(sender),"text":text}}))
    .unwrap()
}
fn texts(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|")
}
/// The page a click or an input shows.
fn page(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .rev()
        .find(|e| e.body.get("reply_markup").is_some())
        .unwrap_or_else(|| panic!("a page: {effects:?}"))
}
fn callbacks(effect: &Effect) -> Vec<String> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.as_array())
        .flatten()
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
async fn count(e: &Engine, user: i64) -> Result<i64> {
    warnings::count_at(e, &e.scope(CHAT), user, AT).await
}
async fn drain(e: &Engine) -> Result<()> {
    for _ in 0..50 {
        let Some(job) = e.db.claim_job(&e.tenant, AT).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, AT).await?;
    }
    anyhow::bail!("job queue did not drain")
}
/// The moderation log of the group, sorted: (actor, target, action,
/// seconds, source).
async fn log(e: &Engine) -> Result<Vec<(i64, i64, String, i64, String)>> {
    let rows: Vec<(i64, i64, String, String)> = sqlx::query_as(&e.db.sql(
        "SELECT actor,target,action,detail FROM moderation_log WHERE tenant=? AND chat_id=? ORDER BY created_at,id",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?;
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|(actor, target, action, detail)| {
            let detail: Value = serde_json::from_str(&detail).unwrap();
            (
                actor,
                target,
                action,
                detail["seconds"].as_i64().unwrap(),
                detail["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    rows.sort();
    Ok(rows)
}
fn entry(
    actor: i64,
    target: i64,
    action: &str,
    seconds: i64,
    source: &str,
) -> (i64, i64, String, i64, String) {
    (actor, target, action.into(), seconds, source.into())
}
fn typed(text: &str) -> Message {
    serde_json::from_value(
        json!({"message_id":1,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":from(OWNER),"text":text}),
    )
    .unwrap()
}

#[tokio::test]
async fn a_warning_is_revoked_once_and_counts_are_shown_to_the_right_people() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    for id in 1..=2 {
        e.handle(&reply(id, ADMIN, "警告", MEMBER), AT).await?;
    }
    assert_eq!(count(&e, MEMBER).await?, 2);
    // One warning back, and the same update run again takes back no other.
    let first = e.handle(&reply(10, ADMIN, "撤销警告", MEMBER), AT).await?;
    assert!(texts(&first).contains("已撤銷") && texts(&first).contains("目前 1/3"));
    assert!(texts(&first).contains("tg://user?id=42"));
    // As the warning notices: the answer deletes itself after five minutes
    // (09-30).
    assert!(
        first
            .iter()
            .filter(|x| x.method == "sendMessage")
            .all(|x| x.body["_after_send"]["delete_after"] == 300),
        "{first:?}"
    );
    let again = e.handle(&reply(10, ADMIN, "撤销警告", MEMBER), AT).await?;
    assert!(texts(&again).contains("目前 1/3"), "{}", texts(&again));
    assert_eq!(count(&e, MEMBER).await?, 1);
    // The word in Traditional script is the same word.
    let traditional = e.handle(&reply(11, ADMIN, "撤銷警告", MEMBER), AT).await?;
    assert!(texts(&traditional).contains("目前 0/3"));
    let none = e.handle(&reply(12, ADMIN, "撤销警告", MEMBER), AT).await?;
    assert!(texts(&none).contains("目前沒有警告"), "{}", texts(&none));
    assert_eq!(count(&e, MEMBER).await?, 0);
    // A count carried over from before 09-28 loses one; a lapsed warning is
    // neither counted nor taken back (and stays stored).
    for (user, weight, at) in [(OTHER, 2, AT - DAY), (44, 1, AT - 40 * DAY)] {
        sqlx::query(&e.db.sql("INSERT INTO warning_events (tenant,chat_id,user_id,message_id,weight,source,actor,created_at) VALUES (?,?,?,0,?,'legacy',0,?)"))
            .bind(&e.tenant).bind(CHAT).bind(user).bind(weight).bind(at).execute(&e.db.pool).await?;
    }
    e.handle(&reply(13, ADMIN, "撤销警告", OTHER), AT).await?;
    assert_eq!(count(&e, OTHER).await?, 1);
    let lapsed = e.handle(&reply(14, ADMIN, "撤销警告", 44), AT).await?;
    assert!(texts(&lapsed).contains("目前沒有警告"));
    let stored: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=44"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(stored, 1);
    // Revocations went on the log once each; the no-ops did not.
    let revoked = log(&e)
        .await?
        .into_iter()
        .filter(|r| r.2 == "revoke")
        .count();
    assert_eq!(revoked, 3);

    // 警告次数: a member learns their own count, even replying to someone.
    e.handle(&reply(20, ADMIN, "警告", MEMBER), AT).await?;
    let own = e.handle(&group(21, MEMBER, "警告次数", None), AT).await?;
    let text = texts(&own);
    assert!(
        text.contains("tg://user?id=42")
            && text.contains("目前警告 1/3")
            && text.contains("有效期 30 天"),
        "{text}"
    );
    assert_eq!(own[0].body["_after_send"]["delete_after"], 30);
    assert_eq!(own[0].body["reply_parameters"]["message_id"], 21);
    let still_own = e.handle(&reply(22, MEMBER, "警告次數", OTHER), AT).await?;
    assert!(texts(&still_own).contains("tg://user?id=42"));
    assert!(!texts(&still_own).contains("tg://user?id=43"));
    // An administrator replying learns the member's.
    let theirs = e.handle(&reply(23, ADMIN, "警告次数", OTHER), AT).await?;
    assert!(texts(&theirs).contains("tg://user?id=43") && texts(&theirs).contains("1/3"));
    // In the asker's language, and "never" when warnings do not lapse.
    e.db.set_preferences(&e.tenant, MEMBER, "zh-CN", "Asia/Shanghai")
        .await?;
    e.db.edit_settings(&scope, "warn", |mut v| {
        v["expire_days"] = json!(0);
        Ok(v)
    })
    .await?;
    let simplified = e.handle(&group(24, MEMBER, "警告次数", None), AT).await?;
    assert!(
        texts(&simplified).contains("永不过期"),
        "{}",
        texts(&simplified)
    );
    e.db.set_preferences(&e.tenant, MEMBER, "en", "Asia/Shanghai")
        .await?;
    let english = e.handle(&group(25, MEMBER, "警告次数", None), AT).await?;
    assert!(texts(&english).contains("warnings (they never lapse)"));

    // Channel identities: nothing asked about them, nothing answered to them.
    assert!(
        e.handle(&reply_to_channel(30, ADMIN, "撤销警告"), AT)
            .await?
            .is_empty()
    );
    assert!(
        e.handle(&reply_to_channel(31, ADMIN, "警告次数"), AT)
            .await?
            .is_empty()
    );
    // Anonymous administrators get the short hint instead.
    for (id, update) in [
        (32, anonymous(32, "撤销警告", Some(MEMBER))),
        (33, anonymous(33, "警告次数", None)),
    ] {
        assert!(e.handle(&update, AT + id * 20).await?.is_empty());
    }
    let hints: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:anonhint:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(hints, 2);

    // Off: the words are ordinary chat.
    e.db.edit_settings(&scope, "warn", |mut v| {
        v["revoke"] = json!(false);
        v["count"] = json!(false);
        Ok(v)
    })
    .await?;
    let before = count(&e, MEMBER).await?;
    let off = e.handle(&reply(40, ADMIN, "撤销警告", MEMBER), AT).await?;
    assert!(!texts(&off).contains("撤銷"));
    assert_eq!(count(&e, MEMBER).await?, before);
    assert!(
        !texts(&e.handle(&group(41, MEMBER, "警告次数", None), AT).await?).contains("目前警告")
    );
    // The words may not repeat another, in either script.
    e.db.edit_settings(&scope, "warn", |mut v| {
        v["revoke"] = json!(true);
        v["count"] = json!(true);
        Ok(v)
    })
    .await?;
    for (field, word) in [("revoke_word", "警告"), ("count_word", "撤銷警告")] {
        let error =
            settings::set_field_checked(&e.db, &scope, "warn", field, &typed(word), |_| Ok(()))
                .await
                .unwrap_err();
        assert!(error.to_string().contains("不能重複"), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn moderation_log_records_every_action_and_expires_after_ninety_days() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "spam",
        &json!({"enabled":true,"links":true,"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    e.db.put_settings(
        &scope,
        "words",
        &json!({"enabled":true,"words":["badword"],"penalty":"warn"}),
    )
    .await?;
    for update in [
        reply(1, ADMIN, "警告", MEMBER),
        reply(2, ADMIN, "撤销警告", MEMBER),
        reply(3, ADMIN, "封", MEMBER),
        group(4, ADMIN, "/unban 42", None),
        group(5, ADMIN, "/mute 43 10m", None),
        reply(6, ADMIN, "解", OTHER),
        group(7, ADMIN, "/kick 44", None),
        reply(8, ADMIN, "咬他", 45),
        group(9, 46, "see https://example.com", None),
        group(10, 48, "badword", None),
        // A ban the platform refuses is not on record.
        reply(11, ADMIN, "封", REFUSED),
    ] {
        e.process(&update, AT).await?;
        drain(&e).await?;
    }
    assert_eq!(api.calls("banChatMember").len(), 3);
    let mut expected = vec![
        entry(ADMIN, MEMBER, "warn", 0, "reply"),
        entry(ADMIN, MEMBER, "revoke", 0, "reply"),
        entry(ADMIN, MEMBER, "ban", 0, "reply"),
        entry(ADMIN, MEMBER, "unban", 0, "command"),
        entry(ADMIN, OTHER, "mute", 600, "command"),
        entry(ADMIN, OTHER, "unmute", 0, "reply"),
        entry(ADMIN, 44, "kick", 0, "command"),
        entry(ADMIN, 45, "bite", 300, "reply"),
        entry(0, 46, "mute", 600, "spam"),
        entry(0, 48, "warn", 0, "words"),
    ];
    expected.sort();
    assert_eq!(log(&e).await?, expected);
    // A job run twice is on record once.
    assert!(
        !modlog::record(
            &e.db,
            &scope,
            &format!("warn:{CHAT}:{MEMBER}:1"),
            &Entry::new(ADMIN, MEMBER, "warn", "reply"),
            AT
        )
        .await?
    );
    // A confirmed member-menu action is recorded from its guard: its length
    // exactly, its kick's release not at all.
    let mut menu = Effect::new(
        "restrictChatMember",
        json!({"chat_id":CHAT,"user_id":OTHER,"until_date":AT+3600,
            "_manual_moderation":{"actor":ADMIN,"action":"mute","expires_at":AT+300,"request":"r1"}}),
    );
    assert_eq!(
        modlog::from_effect(&menu),
        Some(Entry::new(ADMIN, OTHER, "mute", "menu").lasting(3600))
    );
    menu.body["_manual_moderation"]["action"] = json!("kick_release");
    assert_eq!(modlog::from_effect(&menu), None);

    // Kept 90 days: older records leave the page at once and the table on
    // the scheduler's daily round.
    for (id, at) in [("old", AT - 91 * DAY), ("recent", AT - 89 * DAY)] {
        modlog::record(
            &e.db,
            &scope,
            id,
            &Entry::new(ADMIN, OTHER, "warn", "reply"),
            at,
        )
        .await?;
    }
    let (_, total) = modlog::page(&e.db, &scope, None, 0, AT).await?;
    assert_eq!(total, 11);
    schedule_once(&e, AT).await?;
    let stored: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM moderation_log WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(stored, 11);
    // Once a day: the next round the same day clears nothing more.
    modlog::record(
        &e.db,
        &scope,
        "older",
        &Entry::new(ADMIN, OTHER, "warn", "reply"),
        AT - 95 * DAY,
    )
    .await?;
    assert!(!modlog::prune_due(&e.tenant, AT + 60));
    assert!(modlog::prune_due(&e.tenant, AT + DAY));
    assert_eq!(modlog::prune(&e.db, &e.tenant, AT + DAY).await?, 1);
    Ok(())
}

#[tokio::test]
async fn the_log_page_is_admin_only_and_filters_by_member() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    for i in 0..15 {
        let (actor, target) = if i % 4 == 0 {
            (MOD, MEMBER)
        } else {
            (ADMIN, OTHER)
        };
        modlog::record(
            &e.db,
            &scope,
            &format!("r{i:02}"),
            &Entry::new(actor, target, "mute", "reply").lasting(DAY),
            AT - 100 + i,
        )
        .await?;
    }
    modlog::record(
        &e.db,
        &scope,
        "auto",
        &Entry::new(0, 46, "ban", "quickleave"),
        AT,
    )
    .await?;
    // 群組&成員 opens it, beside the member list.
    let watch = e
        .handle(&click(1, ADMIN, &format!("m:{CHAT}:memberwatch")), AT)
        .await?;
    assert!(callbacks(page(&watch)).contains(&format!("mlog:{CHAT}:0")));
    let first = e
        .handle(&click(2, ADMIN, &format!("mlog:{CHAT}:0")), AT)
        .await?;
    let shown = page(&first);
    let text = shown.body["text"].as_str().unwrap();
    assert!(
        text.contains("處置紀錄") && text.contains("共: 16"),
        "{text}"
    );
    assert_eq!(text.matches("\n• ").count(), 10);
    assert!(text.contains("🤖 閃退屏蔽") && text.contains("🚫 封禁"));
    assert!(text.contains("🔇 禁言 1天") && text.contains("Mod @mod_one"));
    let buttons = callbacks(shown);
    assert!(buttons.contains(&format!("mlog:{CHAT}:1")));
    assert!(buttons.contains(&format!("mlog:{CHAT}:find")));
    assert!(buttons.contains(&format!("m:{CHAT}:memberwatch")));
    let second = e
        .handle(&click(3, ADMIN, &format!("mlog:{CHAT}:1")), AT)
        .await?;
    assert_eq!(
        page(&second).body["text"]
            .as_str()
            .unwrap()
            .matches("\n• ")
            .count(),
        6
    );
    // Administrators only (the view reads the short-lived member cache): not
    // an ordinary member, nor one on the moderator list.
    moderators::add(&e.db, &scope, MOD, OWNER, AT).await?;
    for user in [MEMBER, MOD] {
        assert!(
            e.handle(&click(4, user, &format!("mlog:{CHAT}:0")), AT)
                .await
                .is_err()
        );
    }
    // 🔎 filters by @username or id: what the member did or had done to them.
    e.handle(&click(5, ADMIN, &format!("mlog:{CHAT}:find")), AT)
        .await?;
    let wrong = e.handle(&private(6, ADMIN, "@nobody_here"), AT).await?;
    assert!(texts(&wrong).contains("找不到這位成員"));
    let filtered = e.handle(&private(7, ADMIN, "@mod_one"), AT).await?;
    let text = page(&filtered).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("共: 4") && text.contains(&format!("<code>{MOD}</code>")),
        "{text}"
    );
    assert!(!text.contains("Other @other_one"));
    assert!(callbacks(page(&filtered)).contains(&format!("mlog:{CHAT}:0")));
    e.handle(&click(8, ADMIN, &format!("mlog:{CHAT}:find")), AT)
        .await?;
    let by_id = e.handle(&private(9, ADMIN, &OTHER.to_string()), AT).await?;
    let shown = page(&by_id);
    assert!(shown.body["text"].as_str().unwrap().contains("共: 11"));
    assert!(callbacks(shown).contains(&format!("mlog:{CHAT}:1:{OTHER}")));
    // Three languages, every callback within 64 bytes.
    for (language, title) in [
        ("zh-CN", "处置记录"),
        ("en", "Moderation log"),
        ("zh-TW", "處置紀錄"),
    ] {
        e.db.set_preferences(&e.tenant, ADMIN, language, "Asia/Shanghai")
            .await?;
        let effects = e
            .handle(&click(10, ADMIN, &format!("mlog:{CHAT}:1:{OTHER}")), AT)
            .await?;
        let shown = page(&effects);
        assert!(shown.body["text"].as_str().unwrap().contains(title));
        assert!(callbacks(shown).iter().all(|c| c.len() <= 64));
    }
    let long = format!("mlog:{}:999:{}", -1_009_999_999_999_i64, 9_999_999_999_i64);
    assert!(long.len() <= 64);
    Ok(())
}

#[tokio::test]
async fn whoever_operates_the_bot_edits_the_moderator_list() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    // Reached from the reply moderation settings; administrators may look.
    let more = e
        .handle(&click(1, ADMIN, &format!("m:{CHAT}:spam:more")), AT)
        .await?;
    assert!(callbacks(page(&more)).contains(&format!("mods:{CHAT}")));
    let view = e
        .handle(&click(2, ADMIN, &format!("mods:{CHAT}")), AT)
        .await?;
    assert!(
        page(&view).body["text"]
            .as_str()
            .unwrap()
            .contains("（空）")
    );
    assert!(
        e.handle(&click(3, MEMBER, &format!("mods:{CHAT}")), AT)
            .await
            .is_err()
    );
    // Whoever operates the bot changes it (10-10: the bot's owners and the
    // people on 授權名單; the group's creator and its 全權限管理員 before),
    // asked live each time. An administrator the owners gave nothing, every
    // right of the platform's or not, neither sees nor changes it.
    api.set(
        HELPER,
        json!({"status":"administrator","user":{"id":HELPER},"can_change_info":true,
            "can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,
            "can_pin_messages":true,"can_manage_video_chats":true,"can_promote_members":true}),
    );
    for (id, data) in [
        (4, format!("mods:{CHAT}")),
        (40, format!("mods:{CHAT}:set")),
    ] {
        let refused = e.handle(&click(id, HELPER, &data), AT).await.unwrap_err();
        assert!(
            refused.to_string().contains("只有業主和業主授權的人"),
            "{refused}"
        );
    }
    e.handle(&click(41, ADMIN, &format!("mods:{CHAT}:set")), AT)
        .await?;
    e.handle(&click(5, OWNER, &format!("mods:{CHAT}:set")), AT)
        .await?;
    let applied = e
        .handle(
            &private(
                6,
                OWNER,
                &format!("@mod_one\n{MOD2}\nnot-a-name\n@nobody_here\n777000"),
            ),
            AT,
        )
        .await?;
    let text = page(&applied).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("已加入 2 人") && text.contains("not-a-name"),
        "{text}"
    );
    assert!(text.contains("@nobody_here") && text.contains("777000"));
    assert_eq!(moderators::list(&e.db, &scope).await?, vec![MOD, MOD2]);
    for button in callbacks(page(&applied)) {
        assert!(button.len() <= 64, "{button}");
    }
    assert!(callbacks(page(&applied)).contains(&format!("mods:{CHAT}:rm:{MOD2}")));
    // Someone the owners gave nothing cannot finish an edit begun before.
    settings::save_session(
        &e.db,
        &e.tenant,
        HELPER,
        &settings::Session {
            chat: CHAT,
            module: "mod_ui".into(),
            field: "list".into(),
            origin: None,
            sub: None,
        },
        AT,
    )
    .await?;
    assert!(
        e.handle(&private(7, HELPER, "@member_one"), AT)
            .await
            .is_err()
    );
    assert!(!moderators::listed(&e.db, &scope, MEMBER).await?);
    // 🗑 and a leading "-" remove, for whoever operates the bot only.
    assert!(
        e.handle(&click(8, HELPER, &format!("mods:{CHAT}:rm:{MOD2}")), AT)
            .await
            .is_err()
    );
    let removed = e
        .handle(&click(9, OWNER, &format!("mods:{CHAT}:rm:{MOD2}")), AT)
        .await?;
    assert!(
        page(&removed).body["text"]
            .as_str()
            .unwrap()
            .contains("已移出名單")
    );
    e.handle(&click(10, OWNER, &format!("mods:{CHAT}:set")), AT)
        .await?;
    e.handle(&private(11, OWNER, "-@mod_one"), AT).await?;
    assert!(moderators::list(&e.db, &scope).await?.is_empty());
    // A space after the "-" removes as well, and never adds.
    moderators::add(&e.db, &scope, MOD, OWNER, AT).await?;
    e.handle(&click(30, OWNER, &format!("mods:{CHAT}:set")), AT)
        .await?;
    let spaced = e
        .handle(&private(31, OWNER, &format!("- @mod_one\n- {MOD2}")), AT)
        .await?;
    let text = page(&spaced).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("已加入 0 人、移出 1 人") && !text.contains("找不到"),
        "{text}"
    );
    assert!(moderators::list(&e.db, &scope).await?.is_empty());
    // At most 50.
    e.handle(&click(12, OWNER, &format!("mods:{CHAT}:set")), AT)
        .await?;
    let many: Vec<String> = (1000..1051).map(|id| id.to_string()).collect();
    let full = e.handle(&private(13, OWNER, &many.join("\n")), AT).await?;
    assert!(
        page(&full).body["text"]
            .as_str()
            .unwrap()
            .contains("名單已滿 50 人")
    );
    assert_eq!(moderators::list(&e.db, &scope).await?.len(), 50);
    // Fifty of the longest names still fit one message (Telegram takes 4096
    // characters), each still told apart by their id.
    for id in 1000..1050 {
        e.db.save_user(
            &e.tenant,
            &User {
                id,
                first_name: "N".repeat(64),
                last_name: "L".repeat(64),
                username: format!("u{id}{}", "x".repeat(27)),
                ..Default::default()
            },
        )
        .await?;
    }
    let long = e
        .handle(&click(20, OWNER, &format!("mods:{CHAT}")), AT)
        .await?;
    let shown = page(&long).body["text"].as_str().unwrap();
    assert!(shown.chars().count() <= 4096, "{}", shown.chars().count());
    assert!(shown.contains("<code>1000</code>") && shown.contains("<code>1049</code>"));
    // Three languages.
    for (language, title) in [("zh-CN", "处置权限名单"), ("en", "Moderator list")] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
            .await?;
        let effects = e
            .handle(&click(14, OWNER, &format!("mods:{CHAT}")), AT)
            .await?;
        assert!(
            page(&effects).body["text"]
                .as_str()
                .unwrap()
                .contains(title)
        );
    }
    // 導入配置 carries no list, as it carries no titles.
    e.bind(OTHER_CHAT, OWNER).await?;
    groupcmds::copy_settings(
        &e.db,
        &e.tenant,
        CHAT,
        OTHER_CHAT,
        &ServiceConfig::default(),
    )
    .await?;
    assert!(
        moderators::list(&e.db, &e.scope(OTHER_CHAT))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn listed_members_can_warn_ban_unmute_bite_and_revoke_but_not_whitelist_or_open_the_door()
-> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    // Not listed: the words are ordinary chat.
    assert!(!texts(&e.handle(&reply(1, MOD, "警告", MEMBER), AT).await?).contains("警告 ("));
    assert_eq!(count(&e, MEMBER).await?, 0);
    moderators::add(&e.db, &scope, MOD, OWNER, AT).await?;
    let warned = e.handle(&reply(2, MOD, "警告", MEMBER), AT).await?;
    assert!(texts(&warned).contains("(1/3)"), "{}", texts(&warned));
    // `警告 @someone` as well.
    let mention = with(
        group(3, MOD, "警告 @other_one", None),
        "entities",
        json!([{"type":"mention","offset":3,"length":10}]),
    );
    assert!(texts(&e.handle(&mention, AT).await?).contains("(1/3)"));
    assert_eq!(count(&e, OTHER).await?, 1);
    let revoked = e.handle(&reply(4, MOD, "撤销警告", MEMBER), AT).await?;
    assert!(texts(&revoked).contains("目前 0/3"));
    let bitten = e.handle(&reply(5, MOD, "咬他", OTHER), AT).await?;
    assert!(texts(&bitten).contains("tg://user?id=43"));
    // Ban and unmute go out with the bot's rights, checked again when sent.
    for update in [reply(6, MOD, "封", MEMBER), reply(7, MOD, "解", OTHER)] {
        e.process(&update, AT).await?;
        drain(&e).await?;
    }
    assert_eq!(api.calls("banChatMember")[0]["user_id"], MEMBER);
    assert_eq!(api.calls("restrictChatMember")[0]["user_id"], OTHER);
    let mut actions: Vec<String> = log(&e)
        .await?
        .into_iter()
        .filter(|r| r.0 == MOD)
        .map(|r| r.2)
        .collect();
    actions.sort();
    assert_eq!(actions, ["ban", "bite", "revoke", "unmute", "warn", "warn"]);
    // The owner took them off the list before the ban went out: not sent.
    e.process(&reply(8, MOD, "封", OTHER), AT).await?;
    moderators::remove(&e.db, &scope, MOD).await?;
    drain(&e).await?;
    assert_eq!(api.calls("banChatMember").len(), 1);
    moderators::add(&e.db, &scope, MOD, OWNER, AT).await?;
    // The bot without the right to ban says so.
    api.set(
        BOT,
        json!({"status":"administrator","user":{"id":BOT},"can_delete_messages":true}),
    );
    let lacking = e.handle(&reply(9, MOD, "封", MEMBER), AT).await?;
    assert!(texts(&lacking).contains("機器人需要「封鎖使用者」管理權限"));
    api.members.lock().unwrap().remove(&BOT);
    // Whoever left stays listed, but acts only from within the group (a
    // linked discussion group takes comments from outside): every word is
    // refused with a word of why, before anything is counted or queued.
    api.set(MOD, json!({"status":"left","user":{"id":MOD}}));
    e.handle(&reply(20, ADMIN, "警告", OTHER), AT).await?;
    let (warned, bitten) = (count(&e, OTHER).await?, log(&e).await?.len());
    api.calls.lock().unwrap().clear();
    for (id, word) in [
        (21, "警告"),
        (22, "封"),
        (23, "解"),
        (24, "咬他"),
        (25, "撤销警告"),
    ] {
        let effects = e.handle(&reply(id, MOD, word, OTHER), AT).await?;
        assert!(
            texts(&effects).contains("處置權限名單的成員要在群裡才能處置"),
            "{word}: {}",
            texts(&effects)
        );
        assert!(effects.iter().all(|x| x.method == "sendMessage"));
    }
    assert_eq!(count(&e, OTHER).await?, warned);
    assert_eq!(log(&e).await?.len(), bitten);
    assert!(api.calls("banChatMember").is_empty());
    api.members.lock().unwrap().remove(&MOD);
    assert!(moderators::listed(&e.db, &scope, MOD).await?);

    // Not the whitelist, the door, the open/close words or the commands.
    e.db.put_settings(&scope, "cleanup", &CleanupSettings::default())
        .await?;
    e.db.put_settings(
        &scope,
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&reply(11, MOD, "加白", MEMBER), AT).await?;
    let cleanup: CleanupSettings = e.db.settings(&scope, "cleanup").await?;
    assert!(cleanup.whitelist.is_empty());
    let door = e.handle(&group(12, MOD, "开门", None), AT).await?;
    assert!(!texts(&door).contains("已開門"));
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.open_until, 0);
    assert!(
        e.handle(&group(13, MOD, "/ban 42", None), AT)
            .await
            .map_or(true, |effects| effects
                .iter()
                .all(|x| x.method != "banChatMember"))
    );
    Ok(())
}

#[tokio::test]
async fn listed_members_cannot_act_on_admins_or_each_other() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    for user in [MOD, MOD2] {
        moderators::add(&e.db, &scope, user, OWNER, AT).await?;
    }
    for (id, word, target) in [(1, "警告", ADMIN), (2, "封", OWNER), (3, "咬他", ADMIN)] {
        let effects = e.handle(&reply(id, MOD, word, target), AT).await?;
        assert!(
            texts(&effects).contains("群組管理員"),
            "{word}: {}",
            texts(&effects)
        );
        assert!(effects.iter().all(|x| x.method != "banChatMember"));
    }
    for (id, word) in [
        (4, "警告"),
        (5, "封"),
        (6, "解"),
        (7, "咬他"),
        (8, "撤销警告"),
    ] {
        let effects = e.handle(&reply(id, MOD, word, MOD2), AT).await?;
        assert!(
            texts(&effects).contains(LISTED_TARGET),
            "{word}: {}",
            texts(&effects)
        );
        assert!(effects.iter().all(|x| x.method != "banChatMember"));
    }
    assert_eq!(count(&e, MOD2).await?, 0);
    // The administrators, the owner among them, may act on listed members.
    assert!(texts(&e.handle(&reply(9, ADMIN, "警告", MOD2), AT).await?).contains("(1/3)"));
    let banned = e.handle(&reply(10, OWNER, "封", MOD2), AT).await?;
    assert!(banned.iter().any(|x| x.method == "banChatMember"));
    // Listed after the word was said, before the ban went out: not sent.
    e.process(&reply(11, MOD, "封", MEMBER), AT).await?;
    moderators::add(&e.db, &scope, MEMBER, OWNER, AT).await?;
    api.calls.lock().unwrap().clear();
    drain(&e).await?;
    assert!(api.calls("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn listed_administrators_act_by_the_list_where_their_own_rights_fall_short() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    api.set(
        HELPER,
        json!({"status":"administrator","user":{"id":HELPER},"can_delete_messages":true}),
    );
    // On neither list: an administrator the owner did not authorize (1.1)
    // is told so.
    let refused = e.handle(&reply(1, HELPER, "警告", MEMBER), AT).await?;
    assert!(
        texts(&refused).contains("你沒有業主的授權"),
        "{}",
        texts(&refused)
    );
    assert_eq!(count(&e, MEMBER).await?, 0);
    // Listed: the words work as they do for any listed member, with the
    // bot's rights, and never on another listed member.
    moderators::add(&e.db, &scope, HELPER, OWNER, AT).await?;
    let warned = e.handle(&reply(2, HELPER, "警告", MEMBER), AT).await?;
    assert!(texts(&warned).contains("(1/3)"), "{}", texts(&warned));
    e.process(&reply(3, HELPER, "封", OTHER), AT).await?;
    drain(&e).await?;
    assert_eq!(api.calls("banChatMember")[0]["user_id"], OTHER);
    moderators::add(&e.db, &scope, MOD, OWNER, AT).await?;
    let listed = e.handle(&reply(4, HELPER, "警告", MOD), AT).await?;
    assert!(texts(&listed).contains(LISTED_TARGET), "{}", texts(&listed));
    assert_eq!(count(&e, MOD).await?, 0);

    // The owner takes ADMIN off 授權名單 (1.1): an administrator with every
    // right is refused, or (咬他) ignored, until the owner lists them here.
    gouer::bot::operators::remove(&e.db, &e.tenant, ADMIN).await?;
    let refused = e.handle(&reply(5, ADMIN, "警告", MEMBER), AT).await?;
    assert!(
        texts(&refused).contains("你沒有業主的授權"),
        "{}",
        texts(&refused)
    );
    let ignored = e.handle(&reply(6, ADMIN, "咬他", MEMBER), AT).await?;
    assert!(!texts(&ignored).contains("tg://user?id=42"));
    moderators::add(&e.db, &scope, ADMIN, OWNER, AT).await?;
    let warned = e.handle(&reply(7, ADMIN, "警告", MEMBER), AT).await?;
    assert!(texts(&warned).contains("(2/3)"), "{}", texts(&warned));
    let bitten = e.handle(&reply(8, ADMIN, "咬他", MEMBER), AT).await?;
    assert!(
        texts(&bitten).contains("tg://user?id=42"),
        "{}",
        texts(&bitten)
    );
    let revoked = e.handle(&reply(9, ADMIN, "撤销警告", MEMBER), AT).await?;
    assert!(texts(&revoked).contains("目前 1/3"), "{}", texts(&revoked));
    // On record under their own names.
    let mut actions: Vec<(i64, String)> = log(&e).await?.into_iter().map(|r| (r.0, r.2)).collect();
    actions.sort();
    assert_eq!(
        actions,
        [
            (ADMIN, "bite".into()),
            (ADMIN, "revoke".into()),
            (ADMIN, "warn".into()),
            (HELPER, "ban".into()),
            (HELPER, "warn".into()),
        ]
    );
    Ok(())
}
