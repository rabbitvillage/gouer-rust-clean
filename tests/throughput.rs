//! Throughput (D4): the sender administrator cache on the group-message hot
//! path, deletions of one lane sent together, and inbox lanes per chat.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        permission::ADMIN_CACHE_SECONDS,
    },
    db::Database,
    model::{Effect, Update},
    runtime,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
const MEMBER: i64 = 42;
/// The bot's owner, who is in none of the groups here. OWNER created the
/// group and ADMIN administers it; both are on the bot's 授權名單, so what
/// they may do rests on the platform's record of them (第四組), which is
/// what these tests count the lookups of.
const BOSS: i64 = 900;

#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn lookups(&self, user: i64) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == "getChatMember" && b["user_id"] == user)
            .count()
    }
    fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }
    fn sends(&self) -> Vec<(String, Value)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| !m.starts_with("get"))
            .cloned()
            .collect()
    }
}
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", BOSS.to_string()) });
}
fn administrator() -> Value {
    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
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
                self.members
                    .lock()
                    .unwrap()
                    .get(&user)
                    .cloned()
                    .unwrap_or_else(|| match user {
                        OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                        ADMIN | 99 => administrator(),
                        _ => json!({"status":"member","user":{"id":user}}),
                    })
            }
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "sendMessage" => json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}}),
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
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    // The group's creator and its administrator ADMIN manage it: both on
    // the bot's 授權名單.
    for listed in [OWNER, ADMIN] {
        gouer::bot::operators::add(&e.db, &e.tenant, listed, BOSS, 0).await?;
    }
    e.bind(CHAT, OWNER).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn group_message(id: i64, chat: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":chat,"type":"supergroup"},"from":{"id":from,"first_name":"U"},"text":"hello there"});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"U"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn promotion(id: i64, user: i64, old: &str, new: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":{"id":OWNER,"first_name":"O"},"date":AT,
        "old_chat_member":{"status":old,"user":{"id":user,"first_name":"U"}},
        "new_chat_member":new,
    }}))
    .unwrap()
}
async fn warnings(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='warning'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn ordinary_messages_ask_the_platform_once_per_sender_until_members_change() -> Result<()> {
    let (e, api) = setup().await?;
    for id in 1..=3 {
        e.handle(&group_message(id, CHAT, MEMBER, json!({})), AT)
            .await?;
    }
    assert_eq!(
        api.lookups(MEMBER),
        1,
        "one lookup serves the sender's burst"
    );
    // A promotion arrives as a member update: the cached answer is retired.
    api.members.lock().unwrap().insert(MEMBER, administrator());
    let mut promoted = administrator();
    promoted["user"] = json!({"id":MEMBER,"first_name":"U"});
    e.handle(&promotion(10, MEMBER, "member", promoted), AT)
        .await?;
    e.handle(&group_message(11, CHAT, MEMBER, json!({})), AT)
        .await?;
    assert_eq!(api.lookups(MEMBER), 2);
    assert!(e.sender_is_admin(CHAT, MEMBER, AT).await?);
    assert_eq!(api.lookups(MEMBER), 2, "answer served from the cache");
    // The answer also expires on its own.
    e.handle(
        &group_message(12, CHAT, MEMBER, json!({})),
        AT + ADMIN_CACHE_SECONDS + 1,
    )
    .await?;
    assert_eq!(api.lookups(MEMBER), 3);
    Ok(())
}

#[tokio::test]
async fn reply_moderation_checks_the_platform_live_even_when_the_cache_is_stale() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &json!({"enabled":true,"warn_word":"警告","ban_word":"封","limit":3}),
    )
    .await?;
    let reply = |id: i64| {
        group_message(
            id,
            CHAT,
            ADMIN,
            json!({"text":"警告","reply_to_message":{"message_id":1,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"M"},"text":"spam"}}),
        )
    };
    e.handle(&reply(20), AT).await?;
    assert_eq!(warnings(&e).await?, 1);
    // Gone from the group on the platform, but no member update reached the
    // bot yet: the cache still exempts the sender's ordinary messages...
    api.members
        .lock()
        .unwrap()
        .insert(ADMIN, json!({"status":"left","user":{"id":ADMIN}}));
    assert!(e.sender_is_admin(CHAT, ADMIN, AT).await?);
    // ...yet the warning itself is refused by the live check.
    e.handle(&reply(21), AT).await?;
    assert_eq!(warnings(&e).await?, 1);
    Ok(())
}

async fn enqueue(e: &Engine, key: &str, effect: &Effect) -> Result<String> {
    let id = format!("{}:{key}", e.tenant);
    e.db.enqueue(
        &id,
        &e.scope(CHAT),
        "telegram",
        &serde_json::to_value(effect)?,
        AT,
    )
    .await?;
    Ok(id)
}

#[tokio::test]
async fn a_lanes_deletions_go_out_together_without_reordering_other_sends() -> Result<()> {
    let (e, api) = setup().await?;
    let ids = [
        enqueue(
            &e,
            "a",
            &Effect::new("deleteMessages", json!({"chat_id":CHAT,"message_ids":[11]})),
        )
        .await?,
        enqueue(&e, "b", &Effect::delete(CHAT, 12)).await?,
        enqueue(&e, "c", &Effect::message(CHAT, "notice")).await?,
        enqueue(
            &e,
            "d",
            &Effect::new("deleteMessages", json!({"chat_id":CHAT,"message_ids":[14]})),
        )
        .await?,
    ];
    let mut lane = vec![];
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        lane.push(job);
    }
    assert_eq!(lane.len(), 4);
    runtime::execute_lane(&e, lane).await;
    let sends = api.sends();
    assert_eq!(sends.len(), 3, "{sends:?}");
    assert_eq!(sends[0].0, "deleteMessages");
    assert_eq!(sends[0].1["message_ids"], json!([11, 12]));
    assert_eq!(sends[1].0, "sendMessage");
    // A lone deletion goes out exactly as queued.
    assert_eq!(sends[2].0, "deleteMessages");
    assert_eq!(sends[2].1["message_ids"], json!([14]));
    for id in ids {
        let state: String =
            sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE tenant=? AND id=?"))
                .bind(&e.tenant)
                .bind(&id)
                .fetch_one(&e.db.pool)
                .await?;
        assert_eq!(state, "done", "{id}");
    }
    Ok(())
}

#[tokio::test]
async fn inbox_pages_run_one_lane_per_chat_and_finish_every_update() -> Result<()> {
    let (e, _) = setup().await?;
    e.bind(OTHER, OWNER).await?;
    let private: Update = serde_json::from_value(
        json!({"update_id":3,"message":{"message_id":3,"date":AT,"chat":{"id":MEMBER,"type":"private"},"from":{"id":MEMBER,"first_name":"U"},"text":"hi"}}),
    )?;
    let click: Update = serde_json::from_value(
        json!({"update_id":5,"callback_query":{"id":"cb5","from":{"id":MEMBER,"first_name":"U"},"data":"home","message":{"message_id":9,"date":AT,"chat":{"id":MEMBER,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}}),
    )?;
    assert_eq!(
        runtime::lane_of(&group_message(1, CHAT, MEMBER, json!({}))),
        CHAT
    );
    assert_eq!(runtime::lane_of(&private), MEMBER);
    assert_eq!(runtime::lane_of(&click), MEMBER);
    assert_eq!(
        runtime::lane_of(&promotion(
            6,
            MEMBER,
            "left",
            json!({"status":"member","user":{"id":MEMBER}})
        )),
        CHAT
    );
    let batch = json!([
        group_message(1, CHAT, MEMBER, json!({})),
        group_message(2, OTHER, MEMBER, json!({})),
        private,
        group_message(4, CHAT, ADMIN, json!({})),
        click,
    ]);
    // Bot identities are unique across tenants and the Postgres test database
    // persists, so the inbox source gets a fresh one each run.
    let source = (u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into()?)
        % 4_000_000_000_000_000
        + 1) as i64;
    gouer::ingress::bind_bot(&e.db, &e.tenant, source).await?;
    gouer::ingress::store_batch(&e.db, &e.tenant, &batch, AT * 1000, Some(&e.access)).await?;
    let processed = runtime::process_pending(
        &e,
        &tokio::sync::Notify::new(),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await?;
    assert_eq!(processed, 5);
    let pending: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM inbox WHERE tenant=? AND state='pending'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(pending, 0);
    Ok(())
}

#[tokio::test]
async fn opening_views_reuses_the_member_record_and_a_change_asks_once() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&click(1, OWNER, &format!("manage:{CHAT}")), AT)
        .await?;
    let (members, chats) = (api.lookups(OWNER), api.count("getChat"));
    assert!(members <= 1 && chats == 1);
    for (id, data) in [
        (2, format!("m:{CHAT}:spam")),
        (3, format!("m:{CHAT}:welcome")),
        (4, format!("m:{CHAT}:spam:pen")),
        (5, format!("manage:{CHAT}")),
    ] {
        e.handle(&click(id, OWNER, &data), AT).await?;
    }
    assert_eq!(api.lookups(OWNER), members, "views reuse the member record");
    assert_eq!(
        api.count("getChat"),
        chats,
        "the panel reuses the chat overview"
    );
    // A change asks the platform live, once.
    e.handle(
        &click(6, OWNER, &format!("s:{CHAT}:points:enabled:true")),
        AT,
    )
    .await?;
    assert_eq!(api.lookups(OWNER), members + 1);
    let saved: Value = e.db.settings(&e.scope(CHAT), "points").await?;
    assert_eq!(saved["enabled"], true);
    // Everything sits on the first screen: no 更多, no retired paid features.
    let effects = e
        .handle(&click(7, OWNER, &format!("manage:{CHAT}")), AT)
        .await?;
    let panel = effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .unwrap()
        .body
        .to_string();
    assert!(panel.contains(&format!("rxlist:{CHAT}:0")));
    assert!(!panel.contains(&format!("m:{CHAT}:more")));
    assert!(!panel.contains("products:"));
    Ok(())
}

#[tokio::test]
async fn a_setting_change_is_shown_in_place_before_it_is_confirmed() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&click(1, OWNER, &format!("m:{CHAT}:points")), AT)
        .await?;
    api.calls.lock().unwrap().clear();
    let effects = e
        .handle(
            &click(2, OWNER, &format!("s:{CHAT}:points:enabled:true")),
            AT,
        )
        .await?;
    // The handler sent the new page itself, in place, before storing...
    let edits: Vec<Value> = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "editMessageText")
        .map(|(_, b)| b.clone())
        .collect();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["message_id"], 11);
    assert!(edits[0]["text"].as_str().unwrap().contains("✅"));
    // ...the store matched it, so nothing is left to send.
    assert!(
        effects.iter().all(|x| x.body.get("reply_markup").is_none()),
        "{effects:?}"
    );
    let saved: Value = e.db.settings(&e.scope(CHAT), "points").await?;
    assert_eq!(saved["enabled"], true);
    Ok(())
}

#[tokio::test]
async fn a_refused_change_restores_the_page_and_says_why() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&click(1, ADMIN, &format!("m:{CHAT}:points")), AT)
        .await?;
    // Gone from the group without a member update: the cached record still
    // opens views (in a group no owner created, someone listed operates the
    // bot only as its administrator).
    api.members
        .lock()
        .unwrap()
        .insert(ADMIN, json!({"status":"left","user":{"id":ADMIN}}));
    let effects = e
        .handle(
            &click(2, ADMIN, &format!("s:{CHAT}:points:enabled:true")),
            AT,
        )
        .await?;
    assert_eq!(api.count("editMessageText"), 1, "the preview went out");
    let page = effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("the real page comes back");
    assert!(!page.body["text"].as_str().unwrap().contains("✅ 開啟"));
    assert!(
        effects
            .iter()
            .any(|x| x.body["_after_send"]["hint"] == true)
    );
    let saved: Value = e.db.settings(&e.scope(CHAT), "points").await?;
    assert!(saved.is_null() || saved["enabled"] != true);
    Ok(())
}

#[tokio::test]
async fn private_clicks_are_answered_from_their_lane_without_the_job_runner() -> Result<()> {
    let (e, api) = setup().await?;
    let source = (u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into()?)
        % 4_000_000_000_000_000
        + 1) as i64;
    gouer::ingress::bind_bot(&e.db, &e.tenant, source).await?;
    let batch = json!([click(40, OWNER, &format!("manage:{CHAT}"))]);
    gouer::ingress::store_batch(&e.db, &e.tenant, &batch, AT * 1000, Some(&e.access)).await?;
    runtime::process_pending(
        &e,
        &tokio::sync::Notify::new(),
        &tokio_util::sync::CancellationToken::new(),
    )
    .await?;
    // No job runner ran, yet the panel went out in place.
    assert!(
        api.sends()
            .iter()
            .any(|(m, b)| m == "editMessageText" && b["message_id"] == 11)
    );
    let pending: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ? AND kind='telegram' AND state='pending'",
    ))
    .bind(&e.tenant)
    .bind(format!("{}:update:40:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(pending, 0);
    Ok(())
}

#[tokio::test]
async fn member_point_card_and_reaction_views_reuse_lookups_and_changes_ask_live() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&click(1, OWNER, &format!("members:{CHAT}:0")), AT)
        .await?;
    let (members, chats) = (api.lookups(OWNER), api.count("getChat"));
    assert!(members <= 1 && chats <= 1);
    for (id, data) in [
        (2, format!("members:{CHAT}:0")),
        (3, format!("member:{CHAT}:{MEMBER}")),
        (4, format!("membertime:{CHAT}:{MEMBER}:mute")),
        (5, format!("memberhistory:{CHAT}:0")),
        (6, format!("pt:{CHAT}")),
        (7, format!("ptuser:{CHAT}:{MEMBER}")),
        (8, format!("ptselect:{CHAT}:0")),
        (9, format!("ptclear:{CHAT}")),
        (10, format!("cardn:{CHAT}:0")),
        (11, format!("carda:{CHAT}:glass")),
        (12, format!("rxlist:{CHAT}:0")),
    ] {
        e.handle(&click(id, OWNER, &data), AT).await?;
    }
    assert_eq!(api.lookups(OWNER), members, "views reuse the member record");
    assert_eq!(api.count("getChat"), chats, "views reuse the chat overview");
    assert!(api.lookups(MEMBER) <= 1 && api.lookups(99) <= 1);
    // The confirmed 清空資料 changes data: asked live, once.
    e.handle(&click(13, OWNER, &format!("ptclear:{CHAT}:{AT}")), AT)
        .await?;
    assert_eq!(api.lookups(OWNER), members + 1);
    assert_eq!(api.count("getChat"), chats + 1);
    Ok(())
}
