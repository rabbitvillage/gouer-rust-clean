//! 廣播 (10-19, the 業主: a notice to the people who enabled the bot, and the
//! record of who they are for the activity count to come): `bot_activations`
//! is written when the bot arrives, is promoted and is bound; the owners'
//! /broadcast picks the audience, previews, confirms within a minute, sends
//! a second apart behind everything else and reports what landed; one a day.
//! 1.1 補六十五 (11-04): `private_contacts`, everyone who has opened the bot
//! privately and not blocked it, kept from the updates and filled from the
//! archive, is a third audience, off unless ticked.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        broadcast::{self, Draft},
        engine::Engine,
    },
    db::{Database, contacts::Contact},
    model::{Effect, Update},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Once},
};

const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// The owner named in GOUER_OWNER_USERS for this test binary.
const OWNER: i64 = 2;
const OTHER: i64 = 3;
/// Brought the bot into CHAT without binding it; has never opened the bot,
/// so a private send to them is refused (403).
const ADDER: i64 = 21;
/// CHAT's creator on record.
const CREATOR: i64 = 31;
/// LEFT's creator; the bot was removed from LEFT afterwards.
const GONE: i64 = 41;
/// Bought a clone.
const BUYER: i64 = 60;
/// Wrote to the bot privately.
const FAN: i64 = 51;
const FAN2: i64 = 52;
/// Wrote to the bot privately, then deleted the account: refused (403).
const GHOST: i64 = 53;
/// Wrote to the bot privately, then blocked it.
const BLOCKER: i64 = 54;
const CHAT: i64 = -1001;
const LEFT: i64 = -1002;

fn owners_configured() {
    static SET: Once = Once::new();
    // SAFETY: set once, before this binary's tests read it; every test in
    // this binary uses the same value.
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

#[derive(Default)]
struct Api {
    members: Mutex<HashMap<(i64, i64), &'static str>>,
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn set(&self, chat: i64, user: i64, status: &'static str) {
        self.members.lock().unwrap().insert((chat, user), status);
    }
    fn record(user: i64, status: &str) -> Value {
        match status {
            "bot" | "administrator" => json!({"status":"administrator","user":{"id":user},
                "can_restrict_members":true,"can_delete_messages":true,
                "can_pin_messages":true,"can_invite_users":true}),
            status => json!({"status":status,"user":{"id":user}}),
        }
    }
    fn sent_to(&self, method: &str) -> Vec<(i64, Value)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, body)| (body["chat_id"].as_i64().unwrap_or(0), body.clone()))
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
            "getChatMember" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let user = body["user_id"].as_i64().unwrap();
                let status = self.members.lock().unwrap().get(&(chat, user)).copied();
                Self::record(user, status.unwrap_or("left"))
            }
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"Group",
                "permissions":{"can_send_messages":true}}),
            "getChatAdministrators" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let members = self.members.lock().unwrap();
                let mut admins: Vec<(i64, &str)> = members
                    .iter()
                    .filter(|((c, _), s)| {
                        *c == chat && matches!(**s, "creator" | "administrator" | "bot")
                    })
                    .map(|((_, user), status)| (*user, *status))
                    .collect();
                admins.sort();
                Value::Array(admins.iter().map(|(u, s)| Self::record(*u, s)).collect())
            }
            "getMyCommands" => json!([{"command":"start","description":"開始"}]),
            "sendMessage" | "sendPhoto" | "editMessageText" => {
                // ADDER never opened the bot, GHOST's account is gone: the
                // platform refuses.
                if body["chat_id"] == ADDER || body["chat_id"] == GHOST {
                    return Err(ApiError::Rejected {
                        code: 403,
                        retry_after: None,
                    });
                }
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
    for user in [OWNER, OTHER, BUYER] {
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    Ok((e, api))
}
/// A clone of `main`'s bot, bought by BUYER.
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
    clone
        .db
        .set_preferences(&clone.tenant, BUYER, "zh-TW", "Asia/Taipei")
        .await?;
    Ok(clone)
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
/// The bot's own status in `chat` goes from `was` to `now`, by `by`.
fn bot_status(id: i64, chat: i64, by: i64, was: &str, now: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"my_chat_member":{
        "chat":{"id":chat,"type":"supergroup","title":"Group"},
        "from":{"id":by,"first_name":format!("U{by}")},"date":AT,
        "old_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":was},
        "new_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":now}}}))
    .unwrap()
}
/// `user`'s private chat with the bot: they block it (`kicked`) or come
/// back (`member`).
fn private_status(id: i64, user: i64, now: &str) -> Update {
    let was = if now == "kicked" { "member" } else { "kicked" };
    serde_json::from_value(private_status_json(id, user, was, now)).unwrap()
}
fn private_status_json(id: i64, user: i64, was: &str, now: &str) -> Value {
    json!({"update_id":id,"my_chat_member":{
        "chat":{"id":user,"type":"private","first_name":"F"},
        "from":{"id":user,"first_name":"F"},"date":AT,
        "old_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":was},
        "new_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":now}}})
}
fn private_text_json(id: i64, user: i64, text: &str) -> Value {
    json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":user,"type":"private"},"from":{"id":user,"first_name":"F"},"text":text}})
}
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .rev()
        .find(|x| {
            x.body.get("reply_markup").is_some()
                && x.body["_ui"] == true
                && matches!(x.method.as_str(), "sendMessage" | "editMessageText")
        })
        .or_else(|| {
            effects.iter().rev().find(|x| {
                x.body.get("reply_markup").is_some()
                    && matches!(x.method.as_str(), "sendMessage" | "editMessageText")
            })
        })
        .expect("a menu")
}
fn shown(effects: &[Effect]) -> String {
    screen(effects).body["text"].as_str().unwrap().to_owned()
}
fn labels(effects: &[Effect]) -> Vec<Vec<String>> {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|b| b["text"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}
fn press(effects: &[Effect], label: &str) -> String {
    screen(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter())
        .find(|b| b["text"].as_str().is_some_and(|t| t.starts_with(label)))
        .unwrap_or_else(|| panic!("no button {label}: {:?}", labels(effects)))["callback_data"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn refused(result: &Result<Vec<Effect>>, part: &str) -> bool {
    result
        .as_ref()
        .is_err_and(|error| error.to_string().contains(part))
}
/// Run every job due at `at`, in the order the runner would.
async fn run_due(e: &Engine, at: i64) -> Result<usize> {
    let mut ran = 0;
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
        ran += 1;
    }
    Ok(ran)
}
/// The jobs of `e`'s bot as (id, kind, due_at, state).
async fn jobs(e: &Engine) -> Result<Vec<(String, String, i64, String)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT id,kind,due_at,state FROM jobs WHERE tenant=? ORDER BY due_at,id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}
async fn reachable(e: &Engine, user: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT DISTINCT reachable FROM bot_activations WHERE tenant=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(user)
    .fetch_all(&e.db.pool)
    .await?)
}
/// CHAT, brought in by ADDER and bound by OWNER (creator CREATOR); LEFT,
/// bound by OWNER (creator GONE), then the bot removed.
async fn activators(e: &Engine, api: &Api) -> Result<()> {
    api.set(CHAT, BOT, "bot");
    api.set(CHAT, CREATOR, "creator");
    api.set(LEFT, BOT, "bot");
    api.set(LEFT, GONE, "creator");
    e.handle(&bot_status(1, CHAT, ADDER, "left", "member"), AT)
        .await?;
    e.handle(
        &bot_status(2, CHAT, OWNER, "member", "administrator"),
        AT + 1,
    )
    .await?;
    e.handle(&bot_status(3, LEFT, OWNER, "left", "administrator"), AT + 2)
        .await?;
    e.handle(&bot_status(4, LEFT, OWNER, "administrator", "left"), AT + 3)
        .await?;
    Ok(())
}

#[tokio::test]
async fn whoever_brings_the_bot_in_promotes_it_or_binds_it_is_on_record() -> Result<()> {
    let (e, api) = setup().await?;
    activators(&e, &api).await?;
    assert_eq!(
        broadcast::activations(&e.db, &e.tenant, CHAT).await?,
        vec![
            (OWNER, "bound".to_owned()),
            (OWNER, "promoted".to_owned()),
            (ADDER, "added".to_owned()),
            (CREATOR, "creator".to_owned()),
        ]
    );
    // Brought in as an administrator at once: added and promoted both; the
    // bot leaving takes nothing off the record (the group's row is inactive).
    assert_eq!(
        broadcast::activations(&e.db, &e.tenant, LEFT).await?,
        vec![
            (OWNER, "added".to_owned()),
            (OWNER, "bound".to_owned()),
            (OWNER, "promoted".to_owned()),
            (GONE, "creator".to_owned()),
        ]
    );
    let (first, last): (i64, i64) = sqlx::query_as(&e.db.sql(
        "SELECT first_at,last_at FROM bot_activations WHERE tenant=? AND chat_id=? AND user_id=? AND role='added'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(ADDER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!((first, last), (AT, AT));
    // Again later: the first time stays, the last moves.
    e.handle(&bot_status(5, CHAT, ADDER, "left", "member"), AT + 100)
        .await?;
    let (first, last): (i64, i64) = sqlx::query_as(&e.db.sql(
        "SELECT first_at,last_at FROM bot_activations WHERE tenant=? AND chat_id=? AND user_id=? AND role='added'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(ADDER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!((first, last), (AT, AT + 100));
    // The migration's backfill: the creators of the groups bound before
    // 10-19 come in as `creator` with no time.
    let other = uuid::Uuid::new_v4().simple().to_string();
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id,active) VALUES (?,?,'supergroup','Old',77,1)",
    ))
    .bind(&other)
    .bind(-1009)
    .execute(&e.db.pool)
    .await?;
    let backfill = include_str!("../migrations/0035_bot_activations.sql")
        .split(';')
        .map(str::trim)
        .find(|s| s.starts_with("INSERT"))
        .expect("backfill statement")
        .to_owned();
    sqlx::query(
        &e.db
            .sql(&backfill.replace("FROM chats WHERE", "FROM chats WHERE tenant=? AND")),
    )
    .bind(&other)
    .execute(&e.db.pool)
    .await?;
    assert_eq!(
        broadcast::activations(&e.db, &other, -1009).await?,
        vec![(77, "creator".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn the_owner_broadcasts_to_the_activators_and_hears_what_landed() -> Result<()> {
    let (e, api) = setup().await?;
    activators(&e, &api).await?;
    // Clone buyers are the deployment's, not a tenant's: on a shared test
    // database (PostgreSQL) earlier test binaries leave buyers behind, and
    // they would be counted here.
    sqlx::query(&e.db.sql("DELETE FROM child_bots"))
        .execute(&e.db.pool)
        .await?;
    let clone = clone_of(&e).await?;
    // Someone else: the command is not theirs.
    let error = e.handle(&text(10, OTHER, "/broadcast"), AT).await;
    assert!(refused(&error, "只限業主"), "{error:?}");
    // The owner's page: both audiences ticked, groups left out, no content.
    let page = e.handle(&text(11, OWNER, "/broadcast"), AT).await?;
    let body = shown(&page);
    assert!(body.contains("📣 <b>廣播</b>"), "{body}");
    assert!(body.contains("✅ 💎 付費啟用（克隆買家） (1 人)"), "{body}");
    // CREATOR and ADDER; the owner (promoted, bound) is the sender.
    assert!(
        body.contains("✅ 🆓 免費啟用（加機器人進群、升管理員、綁定、群主；目前有效的群） (2 人)"),
        "{body}"
    );
    assert!(body.contains("內容: （尚未設定）"), "{body}");
    assert!(body.contains("今天: 0／1"), "{body}");
    assert_eq!(
        labels(&page),
        vec![
            vec!["✅ 💎 付費啟用", "✅ 🆓 免費啟用"],
            vec!["❌ 含已停用的群"],
            vec!["❌ 💬 私聊過的人"],
            vec!["✏️ 內容", "🔗 按鈕"],
            vec!["« 返回"],
        ]
    );
    // Groups left included: GONE comes in.
    let page = e
        .handle(&click(12, OWNER, &press(&page, "❌ 含已停用的群")), AT)
        .await?;
    assert!(
        shown(&page).contains("含已停用的群） (3 人)"),
        "{}",
        shown(&page)
    );
    let page = e
        .handle(&click(13, OWNER, &press(&page, "✅ 含已停用的群")), AT)
        .await?;
    assert!(shown(&page).contains("目前有效的群） (2 人)"));
    // Nothing to preview without content.
    assert!(!labels(&page).iter().flatten().any(|l| l.contains("預覽")));
    // The content, with its formatting; then a link button.
    let prompt = e
        .handle(&click(14, OWNER, &press(&page, "✏️ 內容")), AT)
        .await?;
    assert!(shown(&prompt).contains("請傳送要廣播的訊息"));
    let page = e
        .handle(
            &say(
                15,
                OWNER,
                json!({"text":"新功能上線：廣播","entities":[{"type":"bold","offset":0,"length":5}]}),
            ),
            AT,
        )
        .await?;
    assert!(
        shown(&page).contains("內容: 新功能上線：廣播"),
        "{}",
        shown(&page)
    );
    assert_eq!(labels(&page)[4], vec!["👁 預覽並發送", "🗑 清除內容"]);
    e.handle(&click(16, OWNER, &press(&page, "🔗 按鈕")), AT)
        .await?;
    let page = e
        .handle(&text(17, OWNER, "官網 - https://example.com"), AT)
        .await?;
    assert!(shown(&page).contains("按鈕: 1"), "{}", shown(&page));
    // Preview: the message as it goes, then the count and the confirmation.
    let preview = e
        .handle(&click(18, OWNER, &press(&page, "👁 預覽並發送")), AT)
        .await?;
    let sample = preview
        .iter()
        .find(|x| {
            x.method == "sendMessage" && x.body["_ui"] != true && x.body.get("text").is_some()
        })
        .expect("the sample");
    assert_eq!(sample.body["chat_id"], OWNER);
    assert_eq!(sample.body["text"], "新功能上線：廣播");
    assert_eq!(sample.body["entities"][0]["type"], "bold");
    assert_eq!(
        sample.body["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://example.com"
    );
    let confirm = shown(&preview);
    assert!(
        confirm.contains("預計寄給 <b>3</b> 人（💎 1、🆓 2）"),
        "{confirm}"
    );
    assert!(confirm.contains("60 秒內按「確認發送」"), "{confirm}");
    assert_eq!(labels(&preview)[0], vec!["🚀 確認發送 (3 人)"]);
    // Too late: the preview must be repeated.
    let late = e
        .handle(&click(19, OWNER, &press(&preview, "🚀 確認發送")), AT + 61)
        .await;
    assert!(refused(&late, "預覽已過期"), "{late:?}");
    // The preview changed the draft's revision: the old page's buttons are
    // stale, a fresh page's work.
    let stale = e
        .handle(&click(20, OWNER, &press(&page, "👁 預覽並發送")), AT + 61)
        .await;
    assert!(refused(&stale, "請重新開啟 /broadcast"), "{stale:?}");
    let page = e.handle(&text(21, OWNER, "/broadcast"), AT + 61).await?;
    let preview = e
        .handle(&click(22, OWNER, &press(&page, "👁 預覽並發送")), AT + 61)
        .await?;
    let sent = e
        .handle(&click(23, OWNER, &press(&preview, "🚀 確認發送")), AT + 70)
        .await?;
    assert!(
        sent.iter().any(|x| x.body["text"]
            .as_str()
            .is_some_and(|t| t.contains("已排入 3 人"))),
        "{sent:?}"
    );
    assert!(shown(&sent).contains("今天: 1／1"), "{}", shown(&sent));
    assert!(
        shown(&sent).contains("寄給 3 人 — 發送中"),
        "{}",
        shown(&sent)
    );
    // One send a person, a second apart, in the queue; the report after.
    let queued: Vec<_> = jobs(&e)
        .await?
        .into_iter()
        .filter(|(id, _, _, _)| id.contains(":bcast:"))
        .collect();
    assert_eq!(queued.len(), 4, "{queued:?}");
    let sends: Vec<i64> = queued
        .iter()
        .filter(|(_, kind, _, _)| kind == "telegram")
        .map(|(_, _, due, _)| *due)
        .collect();
    assert_eq!(sends, vec![AT + 70, AT + 71, AT + 72]);
    let report = queued
        .iter()
        .find(|(_, kind, _, _)| kind == broadcast::REPORT)
        .expect("the report job");
    assert!(report.2 > AT + 72, "{report:?}");
    // The sends go: BUYER and CREATOR get it, ADDER refuses the bot.
    api.calls.lock().unwrap().clear();
    run_due(&e, AT + 80).await?;
    let mut recipients: Vec<i64> = api
        .sent_to("sendMessage")
        .iter()
        .map(|(chat, _)| *chat)
        .collect();
    recipients.sort();
    assert_eq!(recipients, vec![ADDER, CREATOR, BUYER]);
    let (_, body) = &api.sent_to("sendMessage")[0];
    assert_eq!(body["text"], "新功能上線：廣播");
    assert!(body.get("_broadcast").is_none(), "{body}");
    // The report: counted, remembered, and told to the sender.
    api.calls.lock().unwrap().clear();
    run_due(&e, report.2 + 1).await?;
    let told = api.sent_to("sendMessage");
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].0, OWNER);
    assert_eq!(
        told[0].1["text"],
        "📣 廣播已發完：寄給 3 人，送達 2、寄不到 1（沒跟機器人私聊過，或封鎖了機器人）。"
    );
    assert_eq!(reachable(&e, ADDER).await?, vec![-1]);
    assert_eq!(reachable(&e, CREATOR).await?, vec![1]);
    let record = broadcast::record(&e.db, &e.tenant).await?;
    assert_eq!(record.batches.len(), 1);
    assert!(record.batches[0].done);
    assert_eq!(
        (
            record.batches[0].recipients,
            record.batches[0].delivered,
            record.batches[0].failed
        ),
        (3, 2, 1)
    );
    // The page shows it, and the one who could not be reached is counted
    // in the audience for next time.
    let page = e.handle(&text(24, OWNER, "/broadcast"), AT + 200).await?;
    let body = shown(&page);
    assert!(body.contains("寄給 3 人 — 送達 2、寄不到 1"), "{body}");
    assert!(body.contains("其中上次寄不到 1 人"), "{body}");
    // One a day: a second preview today is refused; tomorrow it goes.
    let again = e
        .handle(&click(25, OWNER, &press(&page, "👁 預覽並發送")), AT + 200)
        .await;
    assert!(refused(&again, "今天已經發過 1 次"), "{again:?}");
    let tomorrow = e
        .handle(
            &click(26, OWNER, &press(&page, "👁 預覽並發送")),
            AT + 86_500,
        )
        .await?;
    assert!(
        shown(&tomorrow).contains("其中 1 人上次寄不到"),
        "{}",
        shown(&tomorrow)
    );
    // The audit log has the batch.
    let audited: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='broadcast_sent'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audited, 1);
    // A clone: its buyer broadcasts to their own activators, with no paid
    // group (a clone sells no clones); the deployment's owner is nobody there.
    let error = clone.handle(&text(30, OWNER, "/broadcast"), AT).await;
    assert!(refused(&error, "只限業主"), "{error:?}");
    let page = clone.handle(&text(31, BUYER, "/broadcast"), AT).await?;
    assert_eq!(labels(&page)[0], vec!["✅ 🆓 免費啟用"]);
    assert!(!shown(&page).contains("💎"), "{}", shown(&page));
    Ok(())
}

#[tokio::test]
async fn the_draft_renders_text_or_a_picture_with_its_buttons() -> Result<()> {
    let draft = Draft::default();
    assert!(draft.render(5).is_err());
    let mut draft = Draft {
        content: Some(gouer::content::message::Content {
            text: "看這裡".into(),
            media_kind: Some("photo".into()),
            file_id: Some("f1".into()),
            ..Default::default()
        }),
        buttons: vec![vec![json!({"text":"官網","url":"https://example.com"})]],
        ..Draft::default()
    };
    let effect = draft.render(5)?;
    assert_eq!(effect.method, "sendPhoto");
    assert_eq!(effect.body["chat_id"], 5);
    assert_eq!(effect.body["photo"], "f1");
    assert_eq!(effect.body["caption"], "看這裡");
    assert_eq!(
        effect.body["reply_markup"]["inline_keyboard"][0][0]["text"],
        "官網"
    );
    draft.content.as_mut().unwrap().media_kind = None;
    draft.content.as_mut().unwrap().file_id = None;
    assert_eq!(draft.render(5)?.method, "sendMessage");
    assert_eq!(broadcast::duration_text("zh-TW", 3), "3 秒");
    assert_eq!(broadcast::duration_text("zh-TW", 150), "3 分鐘");
    // Thousands of 💬 people: hours (1.1 補六十五).
    assert_eq!(broadcast::duration_text("zh-TW", 7_199), "120 分鐘");
    assert_eq!(broadcast::duration_text("zh-TW", 12_687), "3.5 小時");
    assert_eq!(
        broadcast::report_text("zh-CN", 10, 8, 1, 1),
        "📣 广播已发完：寄给 10 人，送达 8、寄不到 1（没跟机器人私聊过，或屏蔽了机器人）、结果不明 1。"
    );
    Ok(())
}

#[tokio::test]
async fn whoever_opens_the_bot_privately_is_on_record_until_they_block_it() -> Result<()> {
    let (e, _api) = setup().await?;
    // Writing in the private chat, or pressing a button there: on record,
    // whatever the update itself comes to.
    let _ = e.handle(&text(40, FAN, "你好"), AT).await;
    let _ = e.handle(&click(41, FAN2, "home"), AT + 1).await;
    assert_eq!(e.db.contact(&e.tenant, FAN).await?, Some((AT, AT, 0)));
    assert_eq!(
        e.db.contact(&e.tenant, FAN2).await?,
        Some((AT + 1, AT + 1, 0))
    );
    // Writing in a group says nothing about the private chat.
    let group: Update = serde_json::from_value(json!({"update_id":42,"message":{
        "message_id":42,"date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"Group"},
        "from":{"id":GONE,"first_name":"G"},"text":"大家好"}}))?;
    let _ = e.handle(&group, AT + 2).await;
    assert_eq!(e.db.contact(&e.tenant, GONE).await?, None);
    // Blocked: off the open list. A message received before the block but
    // handled after it does not undo it.
    e.handle(&private_status(43, FAN, "kicked"), AT + 5).await?;
    let _ = e.handle(&text(44, FAN, "晚到的"), AT + 3).await;
    assert_eq!(e.db.contact(&e.tenant, FAN).await?, Some((AT, AT + 5, 1)));
    assert_eq!(e.db.open_contacts(&e.tenant).await?, vec![FAN2]);
    // Back: open again.
    e.handle(&private_status(45, FAN, "member"), AT + 6).await?;
    assert_eq!(e.db.open_contacts(&e.tenant).await?, vec![FAN, FAN2]);
    Ok(())
}

#[tokio::test]
async fn the_people_who_opened_the_bot_are_a_third_audience_off_until_ticked() -> Result<()> {
    let (e, api) = setup().await?;
    activators(&e, &api).await?;
    // FAN, FAN2, GHOST, BLOCKER and CREATOR (an activator too) wrote to the
    // bot; BLOCKER has since blocked it.
    for (id, user) in [
        (50, FAN),
        (51, FAN2),
        (52, GHOST),
        (53, BLOCKER),
        (54, CREATOR),
    ] {
        let _ = e.handle(&text(id, user, "你好"), AT).await;
    }
    e.handle(&private_status(55, BLOCKER, "kicked"), AT + 1)
        .await?;
    // Counted, not ticked; the owner is the sender, BLOCKER is out.
    let page = e.handle(&text(56, OWNER, "/broadcast"), AT + 2).await?;
    let body = shown(&page);
    assert!(
        body.contains("❌ 💬 私聊過機器人的人（不含已封鎖） (4 人)"),
        "{body}"
    );
    assert_eq!(labels(&page)[2], vec!["❌ 💬 私聊過的人"]);
    e.handle(&click(57, OWNER, &press(&page, "✏️ 內容")), AT + 2)
        .await?;
    let page = e.handle(&text(58, OWNER, "週末活動"), AT + 2).await?;
    // Clone buyers left out: on a shared test database (PostgreSQL) other
    // tests' buyers come and go, and child_bots is not this bot's alone.
    let page = e
        .handle(&click(62, OWNER, &press(&page, "✅ 💎 付費啟用")), AT + 2)
        .await?;
    let page = e
        .handle(&click(59, OWNER, &press(&page, "❌ 💬 私聊過的人")), AT + 2)
        .await?;
    assert!(
        shown(&page).contains("✅ 💬 私聊過機器人的人"),
        "{}",
        shown(&page)
    );
    // ADDER and CREATOR (free), CREATOR, FAN, FAN2 and GHOST (chatted):
    // five people, once each.
    let preview = e
        .handle(&click(60, OWNER, &press(&page, "👁 預覽並發送")), AT + 3)
        .await?;
    assert!(
        shown(&preview).contains("預計寄給 <b>5</b> 人（💎 0、🆓 2、💬 4）"),
        "{}",
        shown(&preview)
    );
    let sent = e
        .handle(&click(61, OWNER, &press(&preview, "🚀 確認發送")), AT + 4)
        .await?;
    assert!(
        sent.iter().any(|x| x.body["text"]
            .as_str()
            .is_some_and(|t| t.contains("已排入 5 人"))),
        "{sent:?}"
    );
    run_due(&e, AT + 20).await?;
    let report = jobs(&e)
        .await?
        .into_iter()
        .find(|(_, kind, _, _)| kind == broadcast::REPORT)
        .expect("the report job");
    run_due(&e, report.2 + 1).await?;
    let record = broadcast::record(&e.db, &e.tenant).await?;
    let batch = &record.batches[0];
    assert!(batch.chatted);
    assert_eq!((batch.recipients, batch.delivered, batch.failed), (5, 3, 2));
    // GHOST refused: blocked from now on. ADDER, who never wrote, is not
    // added; CREATOR, who did, stays open.
    assert_eq!(e.db.contact(&e.tenant, GHOST).await?.map(|c| c.2), Some(1));
    assert_eq!(e.db.contact(&e.tenant, ADDER).await?, None);
    assert_eq!(
        e.db.open_contacts(&e.tenant).await?,
        vec![OWNER, CREATOR, FAN, FAN2]
    );
    let audited: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='broadcast_sent'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let audited: Value = serde_json::from_str(&audited)?;
    assert_eq!(
        (audited["chatted"].clone(), audited["chatted_count"].clone()),
        (json!(true), json!(4))
    );
    Ok(())
}

#[tokio::test]
async fn the_migration_fills_the_record_from_the_archive() -> Result<()> {
    let (e, _) = setup().await?;
    let archive = |id: i64, at: i64, body: String| {
        let db = e.db.clone();
        let tenant = e.tenant.clone();
        async move {
            sqlx::query(&db.sql(
                "INSERT INTO update_archive (tenant,update_id,body,disposition,received_at_ms) VALUES (?,?,?,?,?)",
            ))
            .bind(tenant)
            .bind(id)
            .bind(body)
            .bind("done")
            .bind(at * 1000)
            .execute(&db.pool)
            .await
        }
    };
    // FAN wrote, then blocked the bot; FAN2 pressed a button; GHOST blocked
    // it and came back. The rows are not in the order they arrived.
    archive(
        2,
        AT + 5,
        private_status_json(2, FAN, "member", "kicked").to_string(),
    )
    .await?;
    archive(1, AT, private_text_json(1, FAN, "你好").to_string()).await?;
    archive(
        3,
        AT + 1,
        json!({"update_id":3,"callback_query":{"id":"c3",
        "from":{"id":FAN2,"first_name":"F"},"data":"home",
        "message":{"message_id":9,"date":AT,"chat":{"id":FAN2,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}})
        .to_string(),
    )
    .await?;
    archive(
        6,
        AT + 4,
        private_status_json(6, GHOST, "member", "kicked").to_string(),
    )
    .await?;
    archive(
        7,
        AT + 6,
        private_status_json(7, GHOST, "kicked", "member").to_string(),
    )
    .await?;
    // A group message that only quotes the words, and a body that is not
    // JSON: nobody.
    archive(
        4,
        AT + 2,
        json!({"update_id":4,"message":{"message_id":4,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":GONE,"first_name":"G"},
        "text":"{\"type\":\"private\"}"}})
        .to_string(),
    )
    .await?;
    archive(5, AT + 3, "broken \"type\":\"private\"".into()).await?;
    // BLOCKER is on record already: left as it is.
    e.db.note_contact(
        &e.tenant,
        Contact {
            user: BLOCKER,
            blocked: false,
        },
        AT + 8,
    )
    .await?;
    archive(
        8,
        AT + 7,
        private_status_json(8, BLOCKER, "member", "kicked").to_string(),
    )
    .await?;
    let mut conn = e.db.pool.acquire().await?;
    let added = e.db.backfill_contacts(&mut conn).await?;
    drop(conn);
    assert!(added >= 3, "{added}");
    assert_eq!(e.db.contact(&e.tenant, FAN).await?, Some((AT, AT + 5, 1)));
    assert_eq!(
        e.db.contact(&e.tenant, FAN2).await?,
        Some((AT + 1, AT + 1, 0))
    );
    assert_eq!(
        e.db.contact(&e.tenant, GHOST).await?,
        Some((AT + 4, AT + 6, 0))
    );
    assert_eq!(e.db.contact(&e.tenant, GONE).await?, None);
    assert_eq!(
        e.db.contact(&e.tenant, BLOCKER).await?,
        Some((AT + 8, AT + 8, 0))
    );
    assert_eq!(
        e.db.open_contacts(&e.tenant).await?,
        vec![FAN2, GHOST, BLOCKER]
    );
    Ok(())
}
