//! Where features meet on one message (整體審查 09-29): a message the link
//! rules or the cleanup took down at once gets no answer and earns nothing;
//! the points page's deletion is for points answers only; an edited command
//! is not run again; the accounts many share (channel identities, the linked
//! channel's forwards, anonymous administrators) neither check in nor earn
//! points, nor stand in the ranking.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    engagement::points,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const OTHER: i64 = 43;
const BOT: i64 = 99;
/// Telegram's shared accounts (moderation::sender).
const TELEGRAM: i64 = 777_000;
const ANONYMOUS_ADMIN: i64 = 1_087_968_824;
const CHANNEL_BOT: i64 = 136_817_688;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn called(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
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
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群",
                "permissions":{"can_send_messages":true}}),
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
async fn setup(settings: &[(&str, Value)]) -> Result<(Engine, Arc<Api>)> {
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
    for (module, value) in settings {
        e.db.put_settings(&e.scope(CHAT), module, value).await?;
    }
    Ok((e, api))
}
/// `from` (a user's JSON) says `text` in the group, with `extra` fields.
fn said_as(id: i64, from: Value, text: &str, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},"from":from,"text":text});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn user(id: i64) -> Value {
    json!({"id":id,"is_bot":false,"first_name":"M"})
}
fn said(id: i64, from: i64, text: &str) -> Update {
    said_as(id, user(from), text, json!({}))
}
/// The same message, edited.
fn edited(update: &Update) -> Update {
    let mut value = serde_json::to_value(update).unwrap();
    let message = value.as_object_mut().unwrap().remove("message").unwrap();
    value["update_id"] = json!(value["update_id"].as_i64().unwrap() + 1000);
    value["edited_message"] = message;
    serde_json::from_value(value).unwrap()
}
/// What the bot says in the group.
fn replies(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|x| x.method == "sendMessage" && x.body["chat_id"] == CHAT)
        .collect()
}
/// Messages of the group queued for deletion (delete_later).
async fn doomed(e: &Engine) -> Result<Vec<i64>> {
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND body LIKE '%deleteMessages%'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let mut ids = vec![];
    for body in bodies {
        let job: Value = serde_json::from_str(&body)?;
        ids.extend(
            job["body"]["message_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64),
        );
    }
    Ok(ids)
}
async fn bite(e: &Engine, user: i64) -> Result<()> {
    sqlx::query(
        &e.db
            .sql("INSERT INTO bitten_members (tenant,chat_id,user_id,expires_at) VALUES (?,?,?,?)"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .bind(AT + 600)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_message_taken_down_at_once_gets_no_answer_and_earns_nothing() -> Result<()> {
    let (e, _) = setup(&[
        (
            "points",
            json!({"enabled":true,"message_points":1,"checkin_points":5}),
        ),
        ("linkblock", json!({"enabled":true,"notice":true})),
        (
            "keywords",
            json!([{"id":"k1","enabled":true,"keywords":["usdt"],"content":{"text":"Hi there"}}]),
        ),
        ("warn", json!({"bite":true})),
    ])
    .await?;
    bite(&e, MEMBER).await?;
    let scope = e.scope(CHAT);
    // A link: removed with a notice, and nothing else (the keyword matched,
    // the member is bitten).
    for (id, text) in [
        (1, "cheap usdt https://spam.example.com"),
        (2, "签到 https://spam.example.com"),
    ] {
        let effects = e.handle(&said(id, MEMBER, text), AT).await?;
        assert!(replies(&effects).is_empty(), "{text}: {effects:?}");
        assert!(doomed(&e).await?.contains(&id), "{text}");
    }
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 0);
    let notices: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE '%linknotice%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(notices >= 1);
    // The same words without the link are answered as ever.
    let effects = e.handle(&said(3, MEMBER, "cheap usdt"), AT).await?;
    let said_ = replies(&effects);
    assert!(
        said_.iter().any(|x| x.body["text"] == "Hi there") && said_.len() == 2,
        "{effects:?}"
    );
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 1);
    // The cleanup taking a message down at once (a link, 立刻) answers it
    // no more than link blocking does.
    e.db.put_settings(&scope, "linkblock", &json!({"enabled":false}))
        .await?;
    e.db.put_settings(
        &scope,
        "cleanup",
        &json!({"enabled":true,"links":true,"after":0}),
    )
    .await?;
    let effects = e
        .handle(&said(4, MEMBER, "usdt at https://spam.example.com"), AT)
        .await?;
    assert!(replies(&effects).is_empty(), "{effects:?}");
    assert!(doomed(&e).await?.contains(&4));
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 1);
    Ok(())
}

#[tokio::test]
async fn the_points_deletion_is_for_points_answers_only() -> Result<()> {
    let (e, _) = setup(&[
        ("points", json!({"enabled":false,"delete_after":60})),
        ("warn", json!({"bite":true})),
    ])
    .await?;
    bite(&e, MEMBER).await?;
    // 積分 off: the comeback stays, and so does the member's message.
    let effects = e.handle(&said(1, MEMBER, "just chatting"), AT).await?;
    let comeback = replies(&effects);
    assert_eq!(comeback.len(), 1, "{effects:?}");
    assert!(comeback[0].body.get("_after_send").is_none(), "{effects:?}");
    assert!(doomed(&e).await?.is_empty());
    // 積分 on: its answer and the word it answers go; the comeback stays.
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &json!({"enabled":true,"delete_after":60,"checkin_points":5}),
    )
    .await?;
    let effects = e.handle(&said(2, MEMBER, "签到"), AT).await?;
    let said_ = replies(&effects);
    assert_eq!(said_.len(), 2, "{effects:?}");
    let (answer, comeback): (Vec<&&Effect>, Vec<&&Effect>) = said_
        .iter()
        .partition(|x| x.body["text"].as_str().unwrap().contains("簽到成功"));
    assert_eq!(answer[0].body["_after_send"]["delete_after"], 60);
    assert!(comeback[0].body.get("_after_send").is_none(), "{effects:?}");
    assert_eq!(doomed(&e).await?, vec![2]);
    // Ordinary chat with 積分 on: nothing of it deleted either.
    e.handle(&said(3, MEMBER, "more chatting"), AT).await?;
    assert_eq!(doomed(&e).await?, vec![2]);
    Ok(())
}

#[tokio::test]
async fn an_edited_command_is_not_run_again() -> Result<()> {
    let (e, api) = setup(&[(
        "points",
        json!({"enabled":true,"checkin_points":5,"message_points":0}),
    )])
    .await?;
    let scope = e.scope(CHAT);
    let other = json!({"id":OTHER,"is_bot":false,"first_name":"Other","username":"other_member"});
    e.handle(&said_as(1, other, "hi", json!({})), AT).await?;
    let mention = json!({"entities":[{"type":"mention","offset":8,"length":13}]});
    let command = said_as(2, user(OWNER), "/points @other_member 100", mention.clone());
    e.handle(&command, AT).await?;
    assert_eq!(points::balance(&e.db, &scope, OTHER).await?, 100);
    // Fixing a typo is a new update: it credited again.
    let effects = e.handle(&edited(&command), AT).await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(points::balance(&e.db, &scope, OTHER).await?, 100);
    // Chat edited into a command is not run either (it would stay, and run
    // at every further edit).
    let chat = said_as(3, user(OWNER), "points @other_member 100", json!({}));
    e.handle(&chat, AT).await?;
    let mut typed = serde_json::to_value(edited(&chat))?;
    typed["edited_message"]["text"] = json!("/points @other_member 100");
    typed["edited_message"]["entities"] = mention["entities"].clone();
    let effects = e.handle(&serde_json::from_value(typed)?, AT).await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(points::balance(&e.db, &scope, OTHER).await?, 100);
    // /sign answers once; its edit says nothing, as the edited word does.
    let sign = said(4, MEMBER, "/sign");
    assert_eq!(replies(&e.handle(&sign, AT).await?).len(), 1);
    assert!(e.handle(&edited(&sign), AT).await?.is_empty());
    // A moderation command is not carried out again.
    let reply = json!({"reply_to_message":{"message_id":1,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":user(MEMBER),"text":"hi"}});
    let mute = said_as(5, user(OWNER), "/mute", reply);
    let before = api.called("restrictChatMember");
    assert!(e.handle(&edited(&mute), AT).await?.is_empty());
    assert_eq!(api.called("restrictChatMember"), before);
    let queued: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND body LIKE '%restrictChatMember%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(queued, 0);
    Ok(())
}

#[tokio::test]
async fn shared_accounts_neither_check_in_nor_earn_points() -> Result<()> {
    let (e, _) = setup(&[(
        "points",
        json!({"enabled":true,"checkin_points":5,"message_points":1}),
    )])
    .await?;
    let scope = e.scope(CHAT);
    let channel = |id: i64| json!({"sender_chat":{"id":id,"type":"channel","title":"Ch"}});
    // The linked channel's post, forwarded by Telegram.
    let mut forward = channel(-100_888);
    forward["is_automatic_forward"] = json!(true);
    e.handle(
        &said_as(1, user(TELEGRAM), "news of the day", forward.clone()),
        AT,
    )
    .await?;
    // A member posting as their channel, and an anonymous administrator.
    for (id, from, extra) in [
        (2, CHANNEL_BOT, channel(-100_777)),
        (3, ANONYMOUS_ADMIN, channel(CHAT)),
        (4, TELEGRAM, forward.clone()),
    ] {
        for (n, text) in [(0, "签到"), (1, "积分"), (2, "/sign"), (3, "/points")] {
            let update = said_as(id * 10 + n, user(from), text, extra.clone());
            let effects = e.handle(&update, AT).await?;
            assert!(replies(&effects).is_empty(), "{from} {text}: {effects:?}");
        }
        assert_eq!(points::balance(&e.db, &scope, from).await?, 0, "{from}");
    }
    // Anyone may still ask for the ranking.
    let effects = e
        .handle(
            &said_as(50, user(CHANNEL_BOT), "积分排名", channel(-100_777)),
            AT,
        )
        .await?;
    assert_eq!(replies(&effects).len(), 1, "{effects:?}");
    // No points for them from a manager either, and none they had count.
    let reply = json!({"reply_to_message":{"message_id":2,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":user(CHANNEL_BOT),
        "sender_chat":{"id":-100_777,"type":"channel","title":"Ch"},"text":"签到"}});
    let effects = e
        .handle(&said_as(60, user(OWNER), "/points 10", reply), AT)
        .await?;
    assert!(replies(&effects).is_empty(), "{effects:?}");
    assert_eq!(points::balance(&e.db, &scope, CHANNEL_BOT).await?, 0);
    points::adjust(&e.db, &scope, CHANNEL_BOT, 50, "old", "admin").await?;
    // A member checks in as ever.
    let effects = e.handle(&said(70, MEMBER, "签到"), AT).await?;
    assert_eq!(replies(&effects).len(), 1, "{effects:?}");
    let ranking = points::ranking(&e.db, &scope).await?;
    assert!(
        ranking
            .iter()
            .all(|(user, _)| ![TELEGRAM, ANONYMOUS_ADMIN, CHANNEL_BOT].contains(user)),
        "{ranking:?}"
    );
    assert!(ranking.iter().any(|(user, _)| *user == MEMBER));
    Ok(())
}
