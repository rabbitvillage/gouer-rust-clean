use anyhow::{Result, bail};
use async_trait::async_trait;
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update, User},
    moderation::{auth, reaction},
    runtime::execute_job_at_ms,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
};
const AT: i64 = 1_800_000_000;
const GROUP: i64 = -1001;
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    members: Mutex<HashMap<i64, Value>>,
    fail: Mutex<HashMap<(String, i64), bool>>,
    next: AtomicI64,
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
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let user = body["user_id"].as_i64().unwrap_or(0);
        if let Some(unknown) = self.fail.lock().unwrap().get(&(method.into(), user)) {
            return Err(if *unknown {
                ApiError::Transport
            } else {
                ApiError::Rejected {
                    code: 403,
                    retry_after: None,
                }
            });
        }
        Ok(match method {
            "getChatMember" => self
                .members
                .lock()
                .unwrap()
                .get(&user)
                .cloned()
                .unwrap_or_else(|| {
                    if matches!(user, 1 | 2 | 99) {
                        json!({"status":"creator"})
                    } else {
                        json!({"status":"member"})
                    }
                }),
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"測試群","permissions":{"can_send_messages":true}})
            }
            "sendMessage" => {
                json!({"message_id":1000+self.next.fetch_add(1,Ordering::SeqCst),"date":AT})
            }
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "2") });
}
/// User 2 is the bot's owner; user 1, who runs the tests, is on its
/// 授權名單 (10-10: who operates the bot comes from its owners).
async fn setup_url(url: &str) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let db = Database::connect(url).await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let e = Engine {
        db,
        api: api.clone(),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: gouer::access::Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    gouer::bot::operators::add(&e.db, &e.tenant, 1, 2, AT).await?;
    Ok((e, api))
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    setup_url(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
        .await
}
fn user(id: i64) -> User {
    User {
        id,
        first_name: format!("使用者{id}<魚>"),
        ..Default::default()
    }
}
fn cb(data: &str, actor: i64, id: i64, chat: i64, message: i64) -> Update {
    serde_json::from_value(json!({
        "update_id": id,
        "callback_query": {
            "id": format!("cb-{id}"), "from": user(actor), "data": data,
            "message": {
                "message_id": message, "date": AT,
                "chat": {"id": chat, "type": if chat < 0 {"supergroup"} else {"private"}}
            }
        }
    }))
    .unwrap()
}
async fn dispatch(
    e: &Engine,
    u: &Update,
    received_ms: i64,
    processed_at: i64,
) -> Result<Vec<Effect>> {
    e.db.receive_at_ms(&e.tenant, u, received_ms).await?;
    let effects = e.handle(u, processed_at).await?;
    e.db.complete_update(&e.tenant, u.update_id, &effects)
        .await?;
    Ok(effects)
}
async fn pump(e: &Engine, millis: i64) -> Result<()> {
    for _ in 0..200 {
        let Some(job) = e.db.claim_job(&e.tenant, millis / 1000).await? else {
            return Ok(());
        };
        execute_job_at_ms(e, &job, millis).await?;
    }
    bail!("queue did not become idle")
}
async fn begin(e: &Engine) -> Result<reaction::Test> {
    let update = serde_json::from_value(
        json!({"update_id":1,"message":{"message_id":1,"date":AT,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"from":user(1),"text":"測掛"}}),
    )?;
    dispatch(e, &update, AT * 1000, AT).await?;
    pump(e, AT * 1000).await?;
    Ok(reaction::list(&e.db, &e.scope(GROUP), 0).await?.remove(0))
}
async fn answer(
    e: &Engine,
    t: &reaction::Test,
    person: i64,
    update: i64,
    choice: usize,
    elapsed: i64,
) -> Result<()> {
    let u = cb(
        &format!("rx:{}:a:{choice}", t.id),
        person,
        update,
        GROUP,
        t.message,
    );
    dispatch(e, &u, t.started_ms + elapsed, AT + 2).await?;
    Ok(())
}
async fn completed(e: &Engine, ids: &[i64]) -> Result<reaction::Test> {
    let t = begin(e).await?;
    for (i, id) in ids.iter().enumerate() {
        answer(
            e,
            &t,
            *id,
            10 + i as i64,
            t.question.correct,
            250 + i as i64,
        )
        .await?;
    }
    pump(e, t.closes_ms + 1000).await?;
    reaction::get(&e.db, &e.tenant, &t.id).await
}
fn button(effects: &[Effect], prefix: &str) -> String {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|r| r.as_array().into_iter().flatten())
        .filter_map(|b| b["callback_data"].as_str())
        .find(|s| s.starts_with(prefix))
        .unwrap()
        .into()
}
async fn review(e: &Engine, t: &reaction::Test, kind: &str, seq: i64) -> Result<String> {
    let result = e
        .handle(
            &cb(&format!("rx:{}:{kind}:all", t.id), 1, seq, 1, 9),
            AT + 32,
        )
        .await?;
    Ok(button(&result, "rxconfirm:"))
}

#[tokio::test]
async fn group_test_records_first_server_validated_answer_and_never_auto_bans() -> Result<()> {
    let (e, api) = setup().await?;
    let t = begin(&e).await?;
    assert_eq!(t.state, "active");
    assert_eq!(t.closes_ms - t.started_ms, 30_000);
    let wrong = (t.question.correct + 1) % 6;
    answer(&e, &t, 42, 2, wrong, 250).await?;
    answer(&e, &t, 42, 3, t.question.correct, 2000).await?;
    let recorded = reaction::answers(&e.db, &t).await?;
    assert_eq!(recorded.len(), 1);
    assert!(!recorded[0].correct);
    assert_eq!(recorded[0].elapsed_ms, 250);
    for (chat, message, choice) in [
        (-2002, t.message, 0),
        (GROUP, t.message + 1, 0),
        (GROUP, t.message, 99),
    ] {
        assert!(
            e.handle(
                &cb(&format!("rx:{}:a:{choice}", t.id), 43, 9, chat, message),
                AT + 3
            )
            .await
            .is_err()
        );
    }
    pump(&e, t.closes_ms + 1000).await?;
    assert_eq!(
        reaction::get(&e.db, &e.tenant, &t.id).await?.state,
        "closed"
    );
    assert!(api.calls("banChatMember").is_empty());
    assert!(!reaction::listed(&e.db, &e.scope(GROUP), 42, true).await?);
    for body in api
        .calls("sendMessage")
        .into_iter()
        .chain(api.calls("editMessageText"))
    {
        let text = body["text"].as_str().unwrap_or("");
        assert!(
            !["紅包", "红包", "USDT", "領取", "领取"]
                .iter()
                .any(|s| text.contains(s))
        );
        assert!(text.encode_utf16().count() <= 4096);
    }
    Ok(())
}

#[tokio::test]
async fn simultaneous_start_and_replay_create_one_test_per_group() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(GROUP);
    let (a, b) = tokio::join!(
        reaction::start(&e.db, &scope, 1, "zh-TW", "a", AT),
        reaction::start(&e.db, &scope, 1, "zh-TW", "b", AT)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let (test, request) = if let Ok(test) = a {
        (test, "a")
    } else {
        (b?, "b")
    };
    assert_eq!(
        reaction::start(&e.db, &scope, 1, "zh-TW", request, AT + 100)
            .await?
            .id,
        test.id
    );
    let other = reaction::start(&e.db, &e.scope(-1002), 1, "zh-TW", "a", AT).await?;
    assert_ne!(other.id, test.id);
    assert!(
        reaction::get(&e.db, "foreign-tenant", &test.id)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn delayed_inbox_uses_receipt_milliseconds_and_blocks_premature_closure() -> Result<()> {
    let (e, _) = setup().await?;
    let t = begin(&e).await?;
    let u = cb(
        &format!("rx:{}:a:{}", t.id, t.question.correct),
        42,
        2,
        GROUP,
        t.message,
    );
    e.db.receive_at_ms(&e.tenant, &u, t.started_ms + 800)
        .await?;
    // Replayed delivery cannot replace the first observed time.
    assert!(
        !e.db
            .receive_at_ms(&e.tenant, &u, t.started_ms + 50_000)
            .await?
    );
    assert!(!reaction::close(&e.db, &e.tenant, &t.id, AT + 60).await?);
    let effects = e.handle(&u, AT + 60).await?;
    e.db.complete_update(&e.tenant, u.update_id, &effects)
        .await?;
    assert_eq!(reaction::answers(&e.db, &t).await?[0].elapsed_ms, 800);
    assert!(reaction::close(&e.db, &e.tenant, &t.id, AT + 60).await?);
    let late = cb(&format!("rx:{}:a:0", t.id), 43, 3, GROUP, t.message);
    assert!(dispatch(&e, &late, t.closes_ms + 1, AT + 60).await.is_err());
    Ok(())
}

#[tokio::test]
async fn earlier_answer_wins_concurrent_processing_and_negative_time_is_not_suspicious()
-> Result<()> {
    let (e, _) = setup().await?;
    let t = begin(&e).await?;
    let u = user(42);
    let (a, b) = tokio::join!(
        reaction::answer(
            &e.db,
            &e.tenant,
            &t.id,
            &u,
            GROUP,
            t.message,
            0,
            20,
            t.started_ms + 1200,
            AT + 2
        ),
        reaction::answer(
            &e.db,
            &e.tenant,
            &t.id,
            &u,
            GROUP,
            t.message,
            t.question.correct,
            19,
            t.started_ms + 600,
            AT + 2
        )
    );
    a?;
    b?;
    reaction::answer(
        &e.db,
        &e.tenant,
        &t.id,
        &user(43),
        GROUP,
        t.message,
        0,
        18,
        t.started_ms - 20,
        AT + 2,
    )
    .await?;
    let answers = reaction::answers(&e.db, &t).await?;
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].elapsed_ms, 600);
    assert!(answers[0].correct);
    assert_eq!(answers[1].elapsed_ms, -1);
    assert!(!reaction::suspect(&answers[1]));
    Ok(())
}

#[tokio::test]
async fn restart_preserves_test_answers_confirmation_and_closure() -> Result<()> {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite://{}/gouer-reaction-{}.sqlite?mode=rwc",
            std::env::temp_dir().display(),
            uuid::Uuid::new_v4()
        )
    });
    let (mut e, api) = setup_url(&url).await?;
    let t = begin(&e).await?;
    answer(&e, &t, 42, 2, t.question.correct, 500).await?;
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    e.db.migrate().await?;
    pump(&e, t.closes_ms + 1000).await?;
    let t = reaction::get(&e.db, &e.tenant, &t.id).await?;
    let pending = reaction::prepare(&e.db, &t, 1, "ban", "all", "review", AT + 32).await?;
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    let pending = reaction::action(&e.db, &e.tenant, &pending.id).await?;
    reaction::confirm(&e.db, &pending, 1, false, AT + 33).await?;
    pump(&e, (AT + 34) * 1000).await?;
    assert_eq!(api.calls("sendMessage").len(), 1);
    assert_eq!(api.calls("banChatMember").len(), 1);
    assert_eq!(reaction::action_status(&e.db, &pending).await?[0].1, "done");
    Ok(())
}

#[tokio::test]
async fn confirmation_is_owner_bound_cancelable_expiring_and_cannot_target_non_candidates()
-> Result<()> {
    let (e, api) = setup().await?;
    let t = completed(&e, &[42]).await?;
    assert!(
        e.handle(&cb(&format!("rx:{}:ban:all", t.id), 42, 40, 42, 9), AT + 32)
            .await
            .is_err()
    );
    assert!(
        e.handle(&cb(&format!("rx:{}:ban:999", t.id), 1, 41, 1, 9), AT + 32)
            .await
            .is_err()
    );
    let confirm = review(&e, &t, "ban", 42).await?;
    let mut changed =
        reaction::action(&e.db, &e.tenant, confirm.split(':').nth(1).unwrap()).await?;
    changed.targets = vec![999];
    assert!(
        reaction::confirm(&e.db, &changed, 1, false, AT + 33)
            .await
            .is_err()
    );
    for actor in [2, 42] {
        assert!(
            e.handle(&cb(&confirm, actor, 43, actor, 9), AT + 33)
                .await
                .is_err()
        );
    }
    assert!(api.calls("banChatMember").is_empty());
    e.handle(
        &cb(&confirm.replace("rxconfirm:", "rxcancel:"), 1, 44, 1, 9),
        AT + 33,
    )
    .await?;
    assert!(e.handle(&cb(&confirm, 1, 45, 1, 9), AT + 34).await.is_err());
    let expires = review(&e, &t, "ban", 46).await?;
    assert!(
        e.handle(&cb(&expires, 1, 47, 1, 9), AT + 333)
            .await
            .is_err()
    );
    pump(&e, (AT + 340) * 1000).await?;
    assert!(api.calls("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn confirmed_actions_recheck_promotions_and_deduplicate_successful_targets() -> Result<()> {
    let (e, api) = setup().await?;
    let t = completed(&e, &[42, 43]).await?;
    let confirm = review(&e, &t, "ban", 40).await?;
    e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
    api.members
        .lock()
        .unwrap()
        .insert(43, json!({"status":"administrator"}));
    pump(&e, (AT + 34) * 1000).await?;
    assert_eq!(
        api.calls("banChatMember"),
        vec![json!({"chat_id":GROUP,"user_id":42})]
    );
    e.handle(&cb(&confirm, 1, 42, 1, 9), AT + 35).await?;
    pump(&e, (AT + 35) * 1000).await?;
    assert_eq!(api.calls("banChatMember").len(), 1);
    api.members.lock().unwrap().remove(&43);
    let retry = review(&e, &t, "ban", 50).await?;
    e.handle(&cb(&retry, 1, 51, 1, 9), AT + 36).await?;
    pump(&e, (AT + 36) * 1000).await?;
    assert_eq!(api.calls("banChatMember").len(), 2);
    assert_eq!(api.calls("banChatMember")[1]["user_id"], 43);
    Ok(())
}

#[tokio::test]
async fn confirmed_actions_respect_a_later_owner_control_policy() -> Result<()> {
    for kind in ["ban", "blacklist"] {
        let (e, api) = setup().await?;
        api.members.lock().unwrap().insert(
            1,
            json!({"status":"administrator","can_restrict_members":true}),
        );
        // The administrator is on 授權名單 (`setup`) until the owner takes
        // them off.
        let t = completed(&e, &[42]).await?;
        let confirm = review(&e, &t, kind, 40).await?;
        e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
        // The owner takes the administrator off 授權名單 (1.1).
        gouer::bot::operators::remove(&e.db, &e.tenant, 1).await?;
        pump(&e, (AT + 34) * 1000).await?;
        assert!(api.calls("banChatMember").is_empty());
        assert!(!reaction::listed(&e.db, &e.scope(GROUP), 42, true).await?);
        let action = reaction::action(&e.db, &e.tenant, confirm.split(':').nth(1).unwrap()).await?;
        assert_eq!(
            reaction::action_status(&e.db, &action).await?[0].1,
            "cancelled"
        );
    }
    Ok(())
}

#[tokio::test]
async fn uncertain_ban_does_not_repeat_or_block_other_targets() -> Result<()> {
    let (e, api) = setup().await?;
    let t = completed(&e, &[42, 43]).await?;
    api.fail
        .lock()
        .unwrap()
        .insert(("banChatMember".into(), 42), true);
    let confirm = review(&e, &t, "ban", 40).await?;
    e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
    pump(&e, (AT + 34) * 1000).await?;
    let action = reaction::action(&e.db, &e.tenant, confirm.split(':').nth(1).unwrap()).await?;
    let states = reaction::action_status(&e.db, &action).await?;
    assert_eq!(states[0].1, "uncertain");
    assert_eq!(states[1].1, "done");
    let again = review(&e, &t, "ban", 50).await?;
    e.handle(&cb(&again, 1, 51, 1, 9), AT + 35).await?;
    pump(&e, (AT + 200) * 1000).await?;
    assert_eq!(api.calls("banChatMember").len(), 2);
    Ok(())
}

#[tokio::test]
async fn permission_lookup_failure_can_retry_before_any_ban_is_sent() -> Result<()> {
    let (e, api) = setup().await?;
    let t = completed(&e, &[42]).await?;
    let confirm = review(&e, &t, "ban", 40).await?;
    e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
    api.fail
        .lock()
        .unwrap()
        .insert(("getChatMember".into(), 42), true);
    pump(&e, (AT + 34) * 1000).await?;
    assert!(api.calls("banChatMember").is_empty());
    api.fail.lock().unwrap().clear();
    pump(&e, (AT + 40) * 1000).await?;
    assert_eq!(api.calls("banChatMember").len(), 1);
    Ok(())
}

#[tokio::test]
async fn shared_blacklist_requires_confirmation_and_each_groups_opt_in() -> Result<()> {
    let (e, api) = setup().await?;
    let unique = (uuid::Uuid::new_v4().as_u128() % 1_000_000_000_000) as i64 + 1000;
    let t = completed(&e, &[unique]).await?;
    let confirm = review(&e, &t, "blacklist", 40).await?;
    assert!(!reaction::listed(&e.db, &e.scope(GROUP), unique, true).await?);
    e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
    pump(&e, (AT + 34) * 1000).await?;
    assert!(reaction::listed(&e.db, &e.scope(GROUP), unique, true).await?);
    assert!(!reaction::listed(&e.db, &e.scope(GROUP), unique, false).await?);
    assert!(api.calls("banChatMember").is_empty());
    let mut other = e.clone();
    other.tenant = uuid::Uuid::new_v4().simple().to_string();
    // A four-letter username meets 入群驗證's condition (入群審核's, before
    // 09-30), so the first request is approved (with verification off it
    // would wait for the admins).
    let request = |id| {
        serde_json::from_value::<Update>(json!({"update_id":id,"chat_join_request":{"date":AT+40,"chat":{"id":GROUP,"type":"supergroup"},"from":{"id":unique,"is_bot":false,"first_name":"R","username":"abcd"},"user_chat_id":unique}})).unwrap()
    };
    other
        .db
        .put_settings(
            &other.scope(GROUP),
            "verification",
            &json!({"enabled":true,"auto_pass":true,"auto_four_char":true}),
        )
        .await?;
    dispatch(&other, &request(1), (AT + 40) * 1000, AT + 40).await?;
    let queued: i64 = sqlx::query_scalar(
        &other
            .db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE '%:approve:%'"),
    )
    .bind(&other.tenant)
    .fetch_one(&other.db.pool)
    .await?;
    assert_eq!(queued, 1);
    other
        .db
        .put_settings(
            &other.scope(GROUP),
            "verification",
            &auth::Settings {
                block_blacklist: true,
                ..Default::default()
            },
        )
        .await?;
    pump(&other, (AT + 41) * 1000).await?;
    assert!(api.calls("approveChatJoinRequest").is_empty());
    dispatch(&other, &request(2), (AT + 42) * 1000, AT + 42).await?;
    pump(&other, (AT + 42) * 1000).await?;
    assert_eq!(api.calls("declineChatJoinRequest").len(), 1);
    dispatch(&other, &request(3), (AT + 43) * 1000, AT + 43).await?;
    other
        .db
        .put_settings(
            &other.scope(GROUP),
            "verification",
            &auth::Settings::default(),
        )
        .await?;
    pump(&other, (AT + 44) * 1000).await?;
    assert_eq!(api.calls("declineChatJoinRequest").len(), 1);
    Ok(())
}

#[tokio::test]
async fn failed_publication_never_starts_timer_and_a_new_explicit_test_can_replace_it() -> Result<()>
{
    let (e, api) = setup().await?;
    api.fail
        .lock()
        .unwrap()
        .insert(("sendMessage".into(), 0), true);
    let test = begin(&e).await?;
    assert_eq!(test.state, "queued");
    assert_eq!(test.started_ms, 0);
    assert!(
        e.handle(
            &cb(&format!("rx:{}:a:0", test.id), 42, 2, GROUP, 1000),
            AT + 1
        )
        .await
        .is_err()
    );
    api.fail.lock().unwrap().clear();
    let next = reaction::start(
        &e.db,
        &e.scope(GROUP),
        1,
        "zh-TW",
        "new-explicit-request",
        AT + 2,
    )
    .await?;
    pump(&e, (AT + 2) * 1000).await?;
    assert_eq!(
        reaction::get(&e.db, &e.tenant, &test.id).await?.state,
        "delivery_failed"
    );
    assert_eq!(
        reaction::get(&e.db, &e.tenant, &next.id).await?.state,
        "active"
    );
    assert_eq!(api.calls("sendMessage").len(), 2);
    Ok(())
}

#[tokio::test]
async fn late_successful_receipt_recovers_its_own_attempt_and_starts_at_confirmation() -> Result<()>
{
    let (e, api) = setup().await?;
    let test = reaction::start(&e.db, &e.scope(GROUP), 1, "zh-TW", "late-response", AT).await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    assert!(e.db.claim_job(&e.tenant, AT + 121).await?.is_none());
    gouer::content::delivery::received_at_ms(
        &e.db,
        &job,
        &json!({"message_id":900,"date":AT}),
        (AT + 123) * 1000 + 321,
    )
    .await?;
    pump(&e, (AT + 124) * 1000).await?;
    let test = reaction::get(&e.db, &e.tenant, &test.id).await?;
    assert_eq!(test.started_ms, (AT + 123) * 1000 + 321);
    assert_eq!(test.closes_ms, test.started_ms + 30_000);
    assert_eq!(test.message, 900);
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn lost_admin_rights_stop_confirmed_work_and_regular_members_cannot_enable_blacklist()
-> Result<()> {
    let (e, api) = setup().await?;
    let test = completed(&e, &[42]).await?;
    let confirm = review(&e, &test, "ban", 40).await?;
    e.handle(&cb(&confirm, 1, 41, 1, 9), AT + 33).await?;
    api.members.lock().unwrap().insert(
        1,
        json!({"status":"administrator","can_restrict_members":false}),
    );
    pump(&e, (AT + 34) * 1000).await?;
    assert!(api.calls("banChatMember").is_empty());
    // Off the bot's 授權名單 too, they change no setting (10-10: the right
    // to operate comes from the list, not from the rank the platform left
    // them).
    gouer::bot::operators::remove(&e.db, &e.tenant, 1).await?;
    assert!(
        e.handle(
            &cb("f:-1001:verification:block_blacklist", 1, 42, 1, 9),
            AT + 35
        )
        .await
        .is_err()
    );
    let settings: auth::Settings = e.db.settings(&e.scope(GROUP), "verification").await?;
    assert!(!settings.block_blacklist);
    Ok(())
}

#[tokio::test]
async fn live_ranking_retains_thirty_places_and_private_pages_show_all_records() -> Result<()> {
    let (e, _) = setup().await?;
    let t = begin(&e).await?;
    let answers: Vec<_> = (0..35)
        .map(|i| reaction::Answer {
            user: 100 + i,
            name: format!("參加者{i}"),
            elapsed_ms: 1000 + i,
            correct: true,
        })
        .collect();
    let public = reaction::result(&t, &answers, GROUP, 0)?;
    let text = public.body["text"].as_str().unwrap();
    assert!(text.contains("\n30."));
    assert!(!text.contains("\n31."));
    let private = reaction::result(&t, &answers, 1, 3)?;
    assert!(private.body["text"].as_str().unwrap().contains("\n35."));
    assert!(!button(&[private], "rx:").is_empty());
    assert!(reaction::close(&e.db, &e.tenant, &t.id, AT + 31).await?);
    let next = reaction::start(
        &e.db,
        &e.scope(GROUP),
        1,
        "zh-TW",
        "next-queued-question",
        AT + 32,
    )
    .await?;
    let history = reaction::list(&e.db, &e.scope(GROUP), 0).await?;
    assert_eq!(history[0].id, next.id);
    assert_eq!(history[0].state, "queued");
    assert_eq!(history[1].id, t.id);
    Ok(())
}

#[tokio::test]
async fn completed_reaction_results_return_to_the_list_and_group_in_place() -> Result<()> {
    let (e, api) = setup().await?;
    let mut test = completed(&e, &[42]).await?;
    let answers = reaction::answers(&e.db, &test).await?;
    let expected_answers = answers.len();
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 1, language, "Asia/Taipei")
            .await?;
        test.question.language = language.into();
        for destination in [GROUP, 1] {
            let panel = reaction::result(&test, &answers, destination, 0)?;
            // 10-01: the private record offers deletion where the public
            // group result keeps its way back to the group menu.
            let expected_second = if destination == GROUP {
                format!("manage:{GROUP}")
            } else {
                format!("rx:{}:del", test.id)
            };
            let returns = [
                button(std::slice::from_ref(&panel), "rxlist:"),
                button(std::slice::from_ref(&panel), &expected_second),
            ];
            assert_eq!(returns, [format!("rxlist:{GROUP}:0"), expected_second]);
            assert_eq!(
                panel.body["reply_markup"].to_string().contains(":del"),
                destination != GROUP
            );
            for data in returns {
                let mut update = cb(&data, 1, 90, destination, test.message);
                let message = update
                    .callback_query
                    .as_mut()
                    .unwrap()
                    .message
                    .as_mut()
                    .unwrap();
                message.from = Some(User {
                    id: 99,
                    is_bot: true,
                    ..Default::default()
                });
                message.text = Some(panel.body["text"].as_str().unwrap().into());
                let effects = e.handle(&update, AT + 35).await?;
                // Management views open in the admin's private chat: in place
                // from the private result, as a fresh private message from the
                // public group result, which is never edited or deleted.
                if destination == GROUP {
                    let next = effects.iter().find(|x| x.method == "sendMessage").unwrap();
                    assert_eq!(next.body["chat_id"], 1);
                    assert!(effects.iter().all(|x| {
                        !matches!(x.method.as_str(), "editMessageText" | "deleteMessage")
                            && x.body["chat_id"] != GROUP
                    }));
                } else {
                    let next = effects
                        .iter()
                        .find(|x| x.method == "editMessageText")
                        .unwrap();
                    assert_eq!(next.body["chat_id"], destination);
                    assert_eq!(next.body["message_id"], test.message);
                    assert!(effects.iter().all(|x| {
                        !matches!(x.method.as_str(), "sendMessage" | "deleteMessage")
                    }));
                }
                // An ordinary member sees no management data through these buttons.
                update.callback_query.as_mut().unwrap().from = user(42);
                assert!(e.handle(&update, AT + 35).await.is_err());
                if destination == GROUP {
                    update.callback_query.as_mut().unwrap().data =
                        button(std::slice::from_ref(&panel), "home");
                    let effects = e.handle(&update, AT + 35).await?;
                    let home = effects.iter().find(|x| x.method == "sendMessage").unwrap();
                    assert_eq!(home.body["chat_id"], 42);
                    assert!(effects.iter().all(|x| x.body["chat_id"] != GROUP));
                }
            }
        }
    }
    assert_eq!(
        reaction::answers(&e.db, &test).await?.len(),
        expected_answers
    );
    assert!(api.calls("banChatMember").is_empty());
    let mut active = test.clone();
    active.state = "active".into();
    let live = reaction::result(&active, &answers, GROUP, 0)?;
    assert!(live.body["reply_markup"].to_string().contains(":a:"));
    assert!(!live.body["reply_markup"].to_string().contains("rxlist:"));
    Ok(())
}

#[tokio::test]
async fn finished_reaction_record_deletes_after_confirmation_and_never_while_in_flight()
-> Result<()> {
    let (e, api) = setup().await?;
    // An open test cannot be deleted: its timer and answer buttons are live.
    let live = begin(&e).await?;
    assert_eq!(live.state, "active");
    assert!(!reaction::removable(&live));
    let answers = reaction::answers(&e.db, &live).await?;
    assert!(
        !reaction::result(&live, &answers, 1, 0)?.body["reply_markup"]
            .to_string()
            .contains(":del")
    );
    assert!(
        e.handle(&cb(&format!("rx:{}:del", live.id), 1, 50, 1, 9), AT + 2)
            .await
            .is_err()
    );
    assert!(reaction::remove(&e.db, &live, 1, AT + 2).await.is_err());
    let test = completed(&e, &[42, 43]).await?;
    assert_eq!(test.id, live.id);
    assert!(reaction::removable(&test));
    // Asking to delete only shows a confirmation; nothing changes yet.
    let ask = e
        .handle(&cb(&format!("rx:{}:del", test.id), 1, 51, 1, 9), AT + 40)
        .await?;
    assert_eq!(button(&ask, "rx:"), format!("rx:{}:del:yes", test.id));
    assert!(ask.iter().all(|x| x.body["chat_id"] != GROUP));
    assert_eq!(
        reaction::list(&e.db, &e.scope(GROUP), 0).await?[0].id,
        test.id
    );
    // An ordinary member can neither ask nor confirm.
    for data in [
        format!("rx:{}:del", test.id),
        format!("rx:{}:del:yes", test.id),
    ] {
        assert!(e.handle(&cb(&data, 42, 52, 42, 9), AT + 40).await.is_err());
    }
    // A proposal awaiting confirmation keeps the record.
    let cancel = review(&e, &test, "ban", 53)
        .await?
        .replace("rxconfirm:", "rxcancel:");
    assert!(
        e.handle(
            &cb(&format!("rx:{}:del:yes", test.id), 1, 54, 1, 9),
            AT + 41
        )
        .await
        .is_err()
    );
    assert_eq!(
        reaction::get(&e.db, &e.tenant, &test.id).await?.state,
        "closed"
    );
    e.handle(&cb(&cancel, 1, 55, 1, 9), AT + 42).await?;
    // Confirmed deletion: the record leaves the list, its group message is
    // deleted, and the answers stay on record.
    let done = e
        .handle(
            &cb(&format!("rx:{}:del:yes", test.id), 1, 56, 1, 9),
            AT + 43,
        )
        .await?;
    assert_eq!(button(&done, "rxlist:"), format!("rxlist:{GROUP}:0"));
    assert_eq!(button(&done, "manage:"), format!("manage:{GROUP}"));
    assert_eq!(
        reaction::get(&e.db, &e.tenant, &test.id).await?.state,
        "removed"
    );
    assert!(reaction::list(&e.db, &e.scope(GROUP), 0).await?.is_empty());
    assert_eq!(reaction::answers(&e.db, &test).await?.len(), 2);
    assert!(
        e.handle(&cb(&format!("rx:{}:view:0", test.id), 1, 57, 1, 9), AT + 43)
            .await
            .is_err()
    );
    pump(&e, (AT + 44) * 1000).await?;
    assert!(
        api.calls("deleteMessages")
            .iter()
            .any(|body| { body["chat_id"] == GROUP && body["message_ids"][0] == test.message })
    );
    let audit: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND chat_id=? AND action='reaction_removed'",
    ))
    .bind(&e.tenant)
    .bind(GROUP)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audit, 1);
    assert!(api.calls("banChatMember").is_empty());
    // Deleting again is harmless, and the group can run a new test.
    e.handle(
        &cb(&format!("rx:{}:del:yes", test.id), 1, 58, 1, 9),
        AT + 45,
    )
    .await?;
    let next =
        reaction::start(&e.db, &e.scope(GROUP), 1, "zh-TW", "after-removal", AT + 46).await?;
    assert_eq!(
        reaction::list(&e.db, &e.scope(GROUP), 0).await?[0].id,
        next.id
    );
    Ok(())
}
