use anyhow::{Result, bail};
use async_trait::async_trait;
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    content::{
        delivery::{self, AfterSend},
        library,
        message::{Content, Welcome},
    },
    db::Database,
    engagement::{lottery, points},
    model::{Effect, Update, User},
    moderation::auth,
    runtime::execute_job_at,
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
const PRIVATE: i64 = 4242;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    failures: Mutex<HashMap<(String, i64), bool>>,
    members: Mutex<HashMap<(i64, i64), Value>>,
    sequence: AtomicI64,
    /// Rejection status for failed calls; 0 means 403.
    reject_code: Mutex<i64>,
    /// When not 0, any request carrying premium emoji is rejected with this
    /// status, as for a bot whose owner has no Premium (checked first).
    premium_code: Mutex<i64>,
}
impl Api {
    fn calls(&self, method: &str, chat: i64) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == method && b["chat_id"].as_i64().unwrap_or(0) == chat)
            .map(|(_, b)| b.clone())
            .collect()
    }
    fn fail(&self, method: &str, chat: i64, uncertain: bool) {
        self.failures
            .lock()
            .unwrap()
            .insert((method.into(), chat), uncertain);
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
        let premium = *self.premium_code.lock().unwrap();
        if premium != 0 && gouer::bot::emoji::has_premium(&body) {
            return Err(ApiError::Rejected {
                code: premium,
                retry_after: None,
            });
        }
        if let Some(uncertain) = self.failures.lock().unwrap().get(&(method.into(), chat)) {
            return Err(if *uncertain {
                ApiError::Transport
            } else {
                ApiError::Rejected {
                    code: match *self.reject_code.lock().unwrap() {
                        0 => 403,
                        code => code,
                    },
                    retry_after: None,
                }
            });
        }
        Ok(match method {
            "getChatMember" => self.members.lock().unwrap().get(&(chat, body["user_id"].as_i64().unwrap())).cloned().unwrap_or_else(|| {
                if matches!(body["user_id"].as_i64(), Some(1 | 99)) {
                    json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"can_pin_messages":true,"can_edit_messages":true,"can_post_messages":true,"can_invite_users":true})
                } else { json!({"status":"member"}) }
            }),
            "getChat" => json!({"id":chat,"type":if chat == -2001 {"channel"} else {"supergroup"},"title":"測試群","permissions":{"can_send_messages":true,"can_send_photos":false}}),
            "sendMessage" | "sendPhoto" | "sendDice" => json!({"message_id":1000+self.sequence.fetch_add(1, Ordering::SeqCst),"date":AT,"chat":{"id":chat}}),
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: someone who is
/// in none of the groups here (人群權限分組, 10-10). The administrator who
/// runs the tests is on the bot's 授權名單, so what they may do rests on the
/// platform's record of them (第四組), as these tests take it away.
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "900") });
}
async fn setup_url(url: &str) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let db = Database::connect(url).await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    Ok((
        Engine {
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
        },
        api,
    ))
}
/// The administrator 1 manages the group: on its 授權名單 (1.1).
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let (e, api) =
        setup_url(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
            .await?;
    gouer::bot::operators::add(&e.db, &e.tenant, 1, 1, AT).await?;
    Ok((e, api))
}
async fn enqueue(e: &Engine, key: &str, effect: &Effect, at: i64) -> Result<String> {
    let id = format!("{}:{key}", e.tenant);
    e.db.enqueue(
        &id,
        &e.scope(effect.body["chat_id"].as_i64().unwrap_or(0)),
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    Ok(id)
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..100 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    bail!("job queue did not become idle")
}
async fn state(e: &Engine, id: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE tenant=? AND id=?"))
            .bind(&e.tenant)
            .bind(id)
            .fetch_one(&e.db.pool)
            .await?,
    )
}
async fn dispatch(e: &Engine, update: &Update, at: i64) -> Result<()> {
    e.db.receive(&e.tenant, update).await?;
    let effects = e.handle(update, at).await?;
    e.db.complete_update(&e.tenant, update.update_id, &effects)
        .await?;
    Ok(())
}
fn person() -> User {
    User {
        id: 42,
        first_name: "小魚".into(),
        ..Default::default()
    }
}
fn member(id: i64, at: i64, present: bool) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_member":{"date":at,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"old_chat_member":{"status":if present {"left"} else {"member"},"user":person()},"new_chat_member":{"status":if present {"member"} else {"left"},"user":person()}}})).unwrap()
}
fn join_request(id: i64, at: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"chat_join_request":{"date":at,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"from":person(),"user_chat_id":PRIVATE}})).unwrap()
}
async fn configure_join(e: &Engine, verify: bool) -> Result<()> {
    e.db.put_settings(
        &e.scope(GROUP),
        "welcome",
        &Welcome {
            enabled: true,
            content: Content {
                text: "歡迎 {NAME} 加入 {GROUPNAME}".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;
    e.db.put_settings(
        &e.scope(GROUP),
        "verification",
        &auth::Settings {
            enabled: verify,
            timeout_seconds: 30,
            ..Default::default()
        },
    )
    .await
}
async fn challenge(e: &Engine) -> Result<auth::Challenge> {
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=42"),
    )
    .bind(&e.tenant)
    .bind(GROUP)
    .fetch_one(&e.db.pool)
    .await?;
    Ok(serde_json::from_str(&body)?)
}
async fn accept(e: &Engine, at: i64) -> Result<()> {
    let c = challenge(e).await?;
    assert!(auth::answer(&e.db, &e.scope(GROUP), 42, 42, &c.nonce, c.correct, at).await?);
    Ok(())
}

#[tokio::test]
async fn confirmed_receipt_survives_reopen_without_resending_and_finishes_once() -> Result<()> {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite://{}/gouer-delivery-{}.sqlite?mode=rwc",
            std::env::temp_dir().display(),
            uuid::Uuid::new_v4()
        )
    });
    let (mut e, api) = setup_url(&url).await?;
    let mut effect = Effect::message(GROUP, "persistent delivery");
    AfterSend {
        pin: true,
        delete_after: 30,
        record_slot: "receipt-test".into(),
        ..Default::default()
    }
    .attach(&mut effect)?;
    let id = enqueue(&e, "receipt", &effect, AT).await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    let response = api
        .call(
            "sendMessage",
            json!({"chat_id":GROUP,"text":"persistent delivery"}),
        )
        .await?;
    delivery::received(&e.db, &job, &response, AT).await?;
    assert_eq!(state(&e, &id).await?, "delivered");
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    e.db.migrate().await?;
    // Simulate a second stop after claiming the local receipt-completion job.
    let interrupted = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
    assert_eq!(interrupted.kind, "delivery_finish");
    pump(&e, AT + 122).await?;
    delivery::finish(&e.db, &e.tenant, &job.id, AT + 123).await?;
    execute_job_at(&e, &job, AT + 123).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert_eq!(api.calls("pinChatMessage", GROUP).len(), 1);
    assert_eq!(
        api.calls("deleteMessages", GROUP),
        vec![json!({"chat_id":GROUP,"message_ids":[response["message_id"]]})]
    );
    assert_eq!(state(&e, &id).await?, "done");
    assert!(
        api.calls.lock().unwrap().iter().all(|(_, b)| b
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with('_')))
    );
    Ok(())
}

#[tokio::test]
async fn uncertain_send_never_creates_cleanup_or_pin_and_is_not_retried() -> Result<()> {
    let (e, api) = setup().await?;
    api.fail("sendMessage", GROUP, true);
    let mut effect = Effect::message(GROUP, "unknown");
    AfterSend {
        welcome: true,
        pin: true,
        delete_after: 30,
        ..Default::default()
    }
    .attach(&mut effect)?;
    let id = enqueue(&e, "unknown", &effect, AT).await?;
    pump(&e, AT).await?;
    pump(&e, AT + 1000).await?;
    assert_eq!(state(&e, &id).await?, "uncertain");
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert!(api.calls("pinChatMessage", GROUP).is_empty());
    assert!(api.calls("deleteMessages", GROUP).is_empty());
    let slots: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM message_slots WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(slots, 0);
    Ok(())
}

#[tokio::test]
async fn malformed_confirmed_receipt_is_retained_for_review_without_resending() -> Result<()> {
    let (e, api) = setup().await?;
    let mut effect = Effect::message(GROUP, "review");
    AfterSend {
        delete_after: 10,
        ..Default::default()
    }
    .attach(&mut effect)?;
    let id = enqueue(&e, "malformed", &effect, AT).await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    delivery::received(&e.db, &job, &json!({"unexpected":"receipt"}), AT).await?;
    pump(&e, AT + 1).await?;
    pump(&e, AT + 1000).await?;
    assert_eq!(state(&e, &id).await?, "failed");
    let (receipt, error): (String, String) =
        sqlx::query_as(&e.db.sql("SELECT result,last_error FROM jobs WHERE id=?"))
            .bind(&id)
            .fetch_one(&e.db.pool)
            .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&receipt)?["response"]["unexpected"],
        "receipt"
    );
    assert!(error.contains("manual review"));
    assert!(api.calls("sendMessage", GROUP).is_empty());
    assert!(api.calls("deleteMessages", GROUP).is_empty());
    Ok(())
}

#[tokio::test]
async fn concurrent_receipt_completion_creates_one_set_of_followups() -> Result<()> {
    let (e, api) = setup().await?;
    let mut effect = Effect::message(GROUP, "concurrent receipt");
    AfterSend {
        pin: true,
        delete_after: 10,
        ..Default::default()
    }
    .attach(&mut effect)?;
    enqueue(&e, "concurrent", &effect, AT).await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    delivery::received(&e.db, &job, &json!({"message_id":789,"date":AT}), AT).await?;
    let (a, b) = tokio::join!(
        delivery::finish(&e.db, &e.tenant, &job.id, AT + 1),
        delivery::finish(&e.db, &e.tenant, &job.id, AT + 1),
    );
    a?;
    b?;
    pump(&e, AT + 11).await?;
    assert_eq!(
        api.calls("pinChatMessage", GROUP),
        vec![json!({"chat_id":GROUP,"message_id":789,"disable_notification":false})]
    );
    assert_eq!(
        api.calls("deleteMessages", GROUP),
        vec![json!({"chat_id":GROUP,"message_ids":[789]})]
    );
    Ok(())
}

#[tokio::test]
async fn welcome_cleanup_deduplicates_overlapping_rules_and_late_receipts() -> Result<()> {
    let (e, api) = setup().await?;
    for (index, sent_at, message) in [(0, AT, 400), (1, AT + 2, 502), (2, AT + 1, 501)] {
        let mut effect = Effect::message(GROUP, "welcome");
        AfterSend {
            welcome: true,
            delete_previous: true,
            delete_after: 100,
            ..Default::default()
        }
        .attach(&mut effect)?;
        enqueue(&e, &format!("welcome-{index}"), &effect, AT).await?;
        let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
        delivery::received(
            &e.db,
            &job,
            &json!({"message_id":message,"date":sent_at}),
            AT + 3,
        )
        .await?;
        delivery::finish(&e.db, &e.tenant, &job.id, AT + 3).await?;
    }
    pump(&e, AT + 3).await?;
    let mut removed: Vec<i64> = api
        .calls("deleteMessages", GROUP)
        .iter()
        .map(|b| b["message_ids"][0].as_i64().unwrap())
        .collect();
    removed.sort();
    assert_eq!(removed, vec![400, 501]);
    let current: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT message_id FROM message_slots WHERE tenant=? AND chat_id=? AND slot='welcome'",
    ))
    .bind(&e.tenant)
    .bind(GROUP)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(current, 502);
    pump(&e, AT + 104).await?;
    assert_eq!(api.calls("deleteMessages", GROUP).len(), 3);
    Ok(())
}

#[tokio::test]
async fn service_and_membership_events_share_one_welcome_but_rejoin_is_new() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, false).await?;
    let service: Update = serde_json::from_value(
        json!({"update_id":1,"message":{"message_id":11,"date":AT,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"new_chat_members":[person()]}}),
    )?;
    dispatch(&e, &service, AT).await?;
    dispatch(&e, &member(2, AT, true), AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    // 10-03: the welcome opens with the newcomer's @ (the name of a member
    // without a username), a link to them.
    let sent = &api.calls("sendMessage", GROUP)[0];
    assert_eq!(sent["text"], "小魚 歡迎 小魚 加入 測試群");
    assert_eq!(sent["entities"][0]["type"], "text_mention");
    assert_eq!(sent["entities"][0]["user"]["id"], 42);
    dispatch(&e, &member(3, AT + 1, false), AT + 1).await?;
    // Delayed older arrival must not resurrect the previous visit.
    dispatch(&e, &member(4, AT, true), AT + 1).await?;
    pump(&e, AT + 1).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    dispatch(&e, &member(5, AT + 2, true), AT + 2).await?;
    pump(&e, AT + 2).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 2);
    Ok(())
}

#[tokio::test]
async fn verification_welcomes_only_after_confirmed_release_and_cleans_prompt() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &member(1, AT, true), AT).await?;
    pump(&e, AT).await?;
    let first = challenge(&e).await?;
    dispatch(&e, &member(2, AT + 1, true), AT + 1).await?;
    assert_eq!(challenge(&e).await?.nonce, first.nonce);
    assert_eq!(challenge(&e).await?.expires, first.expires);
    accept(&e, AT + 2).await?;
    assert!(auth::pending(&e.db, &e.scope(GROUP), 42).await?);
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    pump(&e, AT + 2).await?;
    assert!(!auth::pending(&e.db, &e.scope(GROUP), 42).await?);
    assert_eq!(api.calls("restrictChatMember", GROUP).len(), 2);
    assert_eq!(
        api.calls("restrictChatMember", GROUP)[1]["permissions"],
        json!({"can_send_messages":true,"can_send_photos":false})
    );
    assert_eq!(api.calls("sendMessage", GROUP).len(), 2);
    assert_eq!(
        api.calls("deleteMessages", GROUP)[0]["message_ids"],
        json!([1000])
    );
    pump(&e, AT + 31).await?;
    assert!(api.calls("banChatMember", GROUP).is_empty());
    assert_eq!(api.calls("deleteMessages", GROUP).len(), 1);
    Ok(())
}

#[tokio::test]
async fn rejected_release_keeps_member_pending_and_never_welcomes() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &member(1, AT, true), AT).await?;
    pump(&e, AT).await?;
    accept(&e, AT + 1).await?;
    api.fail("restrictChatMember", GROUP, false);
    pump(&e, AT + 1).await?;
    assert!(auth::pending(&e.db, &e.scope(GROUP), 42).await?);
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    Ok(())
}

#[tokio::test]
async fn private_request_challenge_survives_manual_approval_and_cleans_private_chat() -> Result<()>
{
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &join_request(1, AT), AT).await?;
    pump(&e, AT).await?;
    let old = challenge(&e).await?;
    assert_eq!(api.calls("sendMessage", PRIVATE).len(), 1);
    assert!(api.calls("sendMessage", GROUP).is_empty());
    dispatch(&e, &member(2, AT + 1, true), AT + 1).await?;
    pump(&e, AT + 1).await?;
    let c = challenge(&e).await?;
    assert_eq!(c.nonce, old.nonce);
    assert!(!c.join_request);
    assert_eq!(api.calls("restrictChatMember", GROUP).len(), 1);
    accept(&e, AT + 2).await?;
    pump(&e, AT + 2).await?;
    assert!(api.calls("approveChatJoinRequest", GROUP).is_empty());
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert_eq!(
        api.calls("deleteMessages", PRIVATE)[0]["message_ids"],
        json!([1000])
    );
    assert!(api.calls("deleteMessages", GROUP).is_empty());
    Ok(())
}

#[tokio::test]
async fn request_approval_then_arrival_does_not_start_second_verification() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &join_request(1, AT), AT).await?;
    pump(&e, AT).await?;
    accept(&e, AT + 1).await?;
    pump(&e, AT + 1).await?;
    let nonce = challenge(&e).await?.nonce;
    dispatch(&e, &member(2, AT + 2, true), AT + 2).await?;
    pump(&e, AT + 2).await?;
    assert_eq!(challenge(&e).await?.nonce, nonce);
    assert_eq!(api.calls("approveChatJoinRequest", GROUP).len(), 1);
    assert!(api.calls("restrictChatMember", GROUP).is_empty());
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    Ok(())
}

#[tokio::test]
async fn ended_visit_cancels_old_challenge_and_welcome_before_network_call() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &member(1, AT, true), AT).await?;
    let old = challenge(&e).await?;
    dispatch(&e, &member(2, AT + 1, false), AT + 1).await?;
    assert!(
        auth::answer(
            &e.db,
            &e.scope(GROUP),
            42,
            42,
            &old.nonce,
            old.correct,
            AT + 2
        )
        .await
        .is_err()
    );
    dispatch(&e, &member(3, AT + 2, true), AT + 2).await?;
    assert_ne!(challenge(&e).await?.nonce, old.nonce);
    pump(&e, AT + 2).await?;
    assert_eq!(api.calls("restrictChatMember", GROUP).len(), 1);
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    accept(&e, AT + 3).await?;
    let release = e.db.claim_job(&e.tenant, AT + 3).await?.unwrap();
    execute_job_at(&e, &release, AT + 3).await?;
    dispatch(&e, &member(4, AT + 4, false), AT + 4).await?;
    pump(&e, AT + 100).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert!(api.calls("banChatMember", GROUP).is_empty());
    Ok(())
}

#[tokio::test]
async fn timeout_kick_still_unbans_after_the_ban_causes_a_leave_event() -> Result<()> {
    let (e, api) = setup().await?;
    configure_join(&e, true).await?;
    dispatch(&e, &member(1, AT, true), AT).await?;
    pump(&e, AT).await?;
    let c = challenge(&e).await?;
    auth::expire(&e.db, &e.scope(GROUP), 42, &c.nonce, AT + 30).await?;
    // Run until ban confirmation, then deliver the platform's member-left event.
    for _ in 0..10 {
        if !api.calls("banChatMember", GROUP).is_empty() {
            break;
        }
        let job = e.db.claim_job(&e.tenant, AT + 30).await?.unwrap();
        execute_job_at(&e, &job, AT + 30).await?;
    }
    assert_eq!(api.calls("banChatMember", GROUP).len(), 1);
    dispatch(&e, &member(2, AT + 30, false), AT + 30).await?;
    pump(&e, AT + 31).await?;
    assert_eq!(api.calls("unbanChatMember", GROUP).len(), 1);
    assert_eq!(
        api.calls("unbanChatMember", GROUP)[0]["only_if_banned"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn lottery_results_and_pins_are_independent_of_failed_winner_notice() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(GROUP);
    let lot = lottery::Lottery {
        title: "測試活動".into(),
        prizes: vec!["獎品".into()],
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &lot, AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.calls("pinChatMessage", GROUP)[0]["message_id"], 1000);
    lottery::join(&e.db, &scope, &lot, 42, &json!({"source":"button"}), AT + 1).await?;
    api.fail("sendMessage", 42, false);
    assert_eq!(
        lottery::draw(&e.db, &scope, &lot.id, AT + 2).await?,
        vec![42]
    );
    pump(&e, AT + 2).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 2);
    assert_eq!(api.calls("sendMessage", 42).len(), 1);
    assert_eq!(api.calls("pinChatMessage", GROUP).len(), 2);
    assert_eq!(api.calls("unpinChatMessage", GROUP)[0]["message_id"], 1000);
    assert_eq!(
        lottery::draw(&e.db, &scope, &lot.id, AT + 3).await?,
        vec![42]
    );
    pump(&e, AT + 3).await?;
    assert_eq!(api.calls("sendMessage", 42).len(), 1);
    assert_eq!(api.calls("sendMessage", GROUP).len(), 2);
    Ok(())
}

#[tokio::test]
async fn private_menu_click_is_acknowledged_at_pickup_not_by_the_engine() -> Result<()> {
    // A private-menu click is acknowledged by the runtime the moment it is
    // picked up, in parallel with handling; the engine's queued effects carry
    // only the response, so a failed acknowledgement can never block it.
    let (e, api) = setup().await?;
    api.fail("answerCallbackQuery", 0, false);
    let update = serde_json::from_value(
        json!({"update_id":1,"callback_query":{"id":"expired","from":{"id":42,"first_name":"Tester"},"data":"languages","message":{"message_id":1,"date":AT,"chat":{"id":42,"type":"private"}}}}),
    )?;
    dispatch(&e, &update, AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.calls("answerCallbackQuery", 0).len(), 0);
    assert_eq!(api.calls("sendMessage", 42).len(), 1);
    // Flows that answer with an alert keep answering from the engine.
    let verify = serde_json::from_value(
        json!({"update_id":2,"callback_query":{"id":"v1","from":{"id":42,"first_name":"Tester"},"data":"v:-1001:42:nonce:0","message":{"message_id":2,"date":AT,"chat":{"id":42,"type":"private"}}}}),
    )?;
    let _ = dispatch(&e, &verify, AT).await;
    assert!(!gouer::bot::ui::early_ack(
        verify.callback_query.as_ref().unwrap()
    ));
    Ok(())
}

#[tokio::test]
async fn points_query_cleans_its_command_and_response_but_ignores_other_bots() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(GROUP),
        "points",
        &points::Settings {
            enabled: true,
            delete_after: 15,
            ..Default::default()
        },
    )
    .await?;
    for (id, text) in [(1, "/points@other_bot"), (2, "/points@test_bot")] {
        let update = serde_json::from_value(
            json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":GROUP,"type":"supergroup"},"from":person(),"text":text}}),
        )?;
        dispatch(&e, &update, AT).await?;
    }
    pump(&e, AT).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert!(api.calls("deleteMessages", GROUP).is_empty());
    pump(&e, AT + 16).await?;
    let mut ids: Vec<i64> = api
        .calls("deleteMessages", GROUP)
        .iter()
        .map(|b| b["message_ids"][0].as_i64().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, vec![2, 1000]);
    Ok(())
}

#[test]
fn original_welcome_placeholders_preserve_mentions_unicode_and_html() -> Result<()> {
    let user = User {
        id: 42,
        first_name: "魚🦀<".into(),
        last_name: "{GROUPNAME}".into(),
        ..Default::default()
    };
    let plain = Content {
        text: "歡迎 {MENTION} {NAME}，{GROUPNAME}".into(),
        ..Default::default()
    }
    .render(GROUP, Some(&user), "魚塘")?;
    assert_eq!(
        plain.body["text"],
        "歡迎 魚🦀< {GROUPNAME} 魚🦀< {GROUPNAME}，魚塘"
    );
    assert_eq!(plain.body["entities"][0]["type"], "text_mention");
    assert_eq!(plain.body["entities"][0]["offset"], 3);
    assert_eq!(
        plain.body["entities"][0]["length"],
        "魚🦀< {GROUPNAME}".encode_utf16().count()
    );
    let html = Content {
        text: "<b>{MENTION}</b> {GROUPNAME}".into(),
        html: true,
        ..Default::default()
    }
    .render(GROUP, Some(&user), "<&>")?;
    assert_eq!(
        html.body["text"],
        "<b><a href=\"tg://user?id=42\">魚🦀&lt; {GROUPNAME}</a></b> &lt;&amp;&gt;"
    );
    Ok(())
}

fn callback(data: &str, request: &str) -> Update {
    serde_json::from_value(json!({"update_id":1,"callback_query":{"id":request,"from":{"id":1,"first_name":"Admin"},"data":data,"message":{"message_id":1,"date":AT,"chat":{"id":1,"type":"private"}}}})).unwrap()
}
async fn draft(e: &Engine) -> Result<library::Record> {
    let record = library::create(&e.db, &e.scope(GROUP), "lot", 1, "draft", AT).await?;
    let item = lottery::Lottery {
        id: record.id.clone(),
        prizes: vec!["獎品".into()],
        closes_at: AT + 3600,
        ..Default::default()
    };
    library::save(&e.db, &record, serde_json::to_value(item)?, "draft", 1, AT).await
}

#[tokio::test]
async fn lottery_setting_checks_exact_pin_right_and_both_channel_publishers() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(GROUP),
        "lottery",
        &lottery::Settings {
            pin_lottery: false,
            pin_result: false,
            push_chat: -2001,
            ..Default::default()
        },
    )
    .await?;
    // Channel editing rights do not grant pinning rights in a group: the
    // bot's, which the listed administrator acts with (1.1).
    api.members.lock().unwrap().insert(
        (GROUP, 99),
        json!({"status":"administrator","can_edit_messages":true,"can_pin_messages":false}),
    );
    assert!(
        e.handle(&callback("f:-1001:lottery:pin_lottery", "pin"), AT)
            .await
            .is_err()
    );
    let settings: lottery::Settings = e.db.settings(&e.scope(GROUP), "lottery").await?;
    assert!(!settings.pin_lottery);
    api.members.lock().unwrap().remove(&(GROUP, 99));
    // The push channel is another chat: there the actor's own right counts.
    api.members.lock().unwrap().insert(
        (-2001, 1),
        json!({"status":"administrator","can_post_messages":false}),
    );
    assert!(
        e.handle(&callback("f:-1001:lottery:push_enabled", "push-actor"), AT)
            .await
            .is_err()
    );
    api.members.lock().unwrap().remove(&(-2001, 1));
    api.members.lock().unwrap().insert(
        (-2001, 99),
        json!({"status":"administrator","can_post_messages":false}),
    );
    assert!(
        e.handle(&callback("f:-1001:lottery:push_enabled", "push-bot"), AT)
            .await
            .is_err()
    );
    let settings: lottery::Settings = e.db.settings(&e.scope(GROUP), "lottery").await?;
    assert!(!settings.push_enabled);
    api.members.lock().unwrap().remove(&(-2001, 99));
    e.handle(&callback("f:-1001:lottery:push_enabled", "push-ok"), AT)
        .await?;
    let settings: lottery::Settings = e.db.settings(&e.scope(GROUP), "lottery").await?;
    assert!(settings.push_enabled);
    Ok(())
}

#[tokio::test]
async fn lottery_publish_rechecks_revoked_rights_and_changed_destinations() -> Result<()> {
    let (e, api) = setup().await?;
    let record = draft(&e).await?;
    let approved = lottery::Settings {
        push_enabled: true,
        push_chat: -2001,
        ..Default::default()
    };
    e.db.put_settings(&e.scope(GROUP), "lottery", &approved)
        .await?;
    let publish = callback(
        &format!("ed:{}:{}:yes_publish", record.id, record.revision),
        "publish",
    );
    for (chat, actor, denied) in [
        // The actor gone from the group (in a group no owner created,
        // someone listed operates the bot only as its administrator).
        (GROUP, 1, json!({"status":"left"})),
        (
            GROUP,
            99,
            json!({"status":"administrator","can_pin_messages":false}),
        ),
        (-2001, 1, json!({"status":"member"})),
        (
            -2001,
            99,
            json!({"status":"administrator","can_post_messages":false}),
        ),
    ] {
        api.members.lock().unwrap().insert((chat, actor), denied);
        assert!(e.handle(&publish, AT).await.is_err());
        assert_eq!(
            library::get(&e.db, &e.tenant, &record.id).await?.state,
            "draft"
        );
        assert!(lottery::get(&e.db, &e.tenant, &record.id).await.is_err());
        api.members.lock().unwrap().remove(&(chat, actor));
    }
    let changed = lottery::Settings {
        push_chat: -2002,
        ..approved.clone()
    };
    e.db.put_settings(&e.scope(GROUP), "lottery", &changed)
        .await?;
    assert!(
        library::publish_lottery_checked(&e.db, &record, 1, AT, &approved, "test_bot")
            .await
            .is_err()
    );
    assert_eq!(
        library::get(&e.db, &e.tenant, &record.id).await?.state,
        "draft"
    );
    let mut stored = serde_json::to_value(&approved)?;
    stored["future_option"] = json!("preserve this field");
    e.db.put_settings(&e.scope(GROUP), "lottery", &stored)
        .await?;
    e.handle(&publish, AT).await?;
    let after: Value = e.db.settings(&e.scope(GROUP), "lottery").await?;
    assert_eq!(after["future_option"], stored["future_option"]);
    pump(&e, AT).await?;
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert_eq!(api.calls("sendMessage", -2001).len(), 1);
    assert!(api.calls("sendMessage", -2002).is_empty());
    Ok(())
}

#[tokio::test]
async fn cancelling_before_publication_sends_only_cancellation_and_refunds_once() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(GROUP);
    let lot = lottery::Lottery {
        kind: lottery::Kind::Points,
        cost: 5,
        prizes: vec!["獎品".into()],
        ..Default::default()
    };
    points::adjust(&e.db, &scope, 42, 10, "seed", "test").await?;
    lottery::create(&e.db, &scope, &lot, AT).await?;
    lottery::join(&e.db, &scope, &lot, 42, &json!({"source":"button"}), AT + 1).await?;
    assert!(lottery::cancel(&e.db, &scope, &lot.id).await?);
    assert!(!lottery::cancel(&e.db, &scope, &lot.id).await?);
    pump(&e, AT + 2).await?;
    assert_eq!(
        state(&e, &format!("lottery-publish:{}", lot.id)).await?,
        "cancelled"
    );
    assert_eq!(api.calls("sendMessage", GROUP).len(), 1);
    assert!(
        api.calls("sendMessage", GROUP)[0]["text"]
            .as_str()
            .unwrap()
            .contains("取消")
    );
    assert!(api.calls("pinChatMessage", GROUP).is_empty());
    assert_eq!(points::balance(&e.db, &scope, 42).await?, 10);
    Ok(())
}

#[tokio::test]
async fn entry_cleanup_only_deletes_accepted_dice_and_report_messages_in_their_chat() -> Result<()>
{
    let (e, api) = setup().await?;
    let scope = e.scope(GROUP);
    e.db.put_settings(
        &scope,
        "lottery",
        &lottery::Settings {
            delete_entry: 10,
            pin_lottery: false,
            pin_result: false,
            ..Default::default()
        },
    )
    .await?;
    let dice = lottery::Lottery {
        kind: lottery::Kind::Dice,
        dice_target: 6,
        ..Default::default()
    };
    let report = lottery::Lottery {
        kind: lottery::Kind::Report,
        report_chat: -1002,
        report_keyword: "報到".into(),
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &dice, AT).await?;
    lottery::create(&e.db, &scope, &report, AT).await?;
    let messages = [
        json!({"dice":{"emoji":"🎲","value":5}}),
        json!({"dice":{"emoji":"🎯","value":6}}),
        json!({"dice":{"emoji":"🎲","value":6},"forward_origin":{"type":"user"}}),
        json!({"dice":{"emoji":"🎲","value":6}}),
        json!({"dice":{"emoji":"🎲","value":6}}),
        json!({"text":"無關文字"}),
        json!({"text":"報到"}),
    ];
    for (i, payload) in messages.into_iter().enumerate() {
        let id = i as i64 + 1;
        let mut message = json!({"message_id":id,"date":AT,"chat":{"id":if i>=5 {-1002} else {GROUP},"type":"supergroup"},"from":person()});
        message
            .as_object_mut()
            .unwrap()
            .extend(payload.as_object().unwrap().clone());
        let update = serde_json::from_value(json!({"update_id":id,"message":message}))?;
        dispatch(&e, &update, AT + 1).await?;
    }
    pump(&e, AT + 12).await?;
    assert_eq!(
        api.calls("deleteMessages", GROUP),
        vec![json!({"chat_id":GROUP,"message_ids":[4]})]
    );
    assert_eq!(
        api.calls("deleteMessages", -1002),
        vec![json!({"chat_id":-1002,"message_ids":[7]})]
    );
    Ok(())
}

/// A management menu triggered in a group is sent privately. When the private
/// send is rejected (the admin never opened a chat with the bot), the group gets
/// the deep-link fallback instead of the "sent privately" notice, and nothing
/// stays pending.
#[tokio::test]
async fn rejected_private_menu_falls_back_to_a_group_deep_link_and_cancels_the_notice() -> Result<()>
{
    let (e, api) = setup().await?;
    api.members
        .lock()
        .unwrap()
        .insert((GROUP, 1), json!({"status":"creator","user":{"id":1}}));
    e.bind(GROUP, 1).await?;
    let command: Update = serde_json::from_value(
        json!({"update_id":700,"message":{"message_id":700,"date":AT,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"from":{"id":1,"first_name":"Admin"},"text":"/manage"}}),
    )?;

    // Happy path first: private menu, then a plain group notice.
    dispatch(&e, &command, AT).await?;
    pump(&e, AT).await?;
    let menu = api.calls("sendMessage", 1);
    assert_eq!(menu.len(), 1);
    assert!(menu[0]["reply_markup"]["inline_keyboard"].is_array());
    assert!(menu[0].get("_on_reject").is_none());
    let notice = api.calls("sendMessage", GROUP);
    assert_eq!(notice.len(), 1);
    assert!(notice[0].get("reply_markup").is_none());
    assert!(notice[0]["text"].as_str().unwrap().contains("私訊"));

    // Now the private send is rejected.
    api.calls.lock().unwrap().clear();
    api.fail("sendMessage", 1, false);
    let mut again = command.clone();
    again.update_id = 701;
    again.message.as_mut().unwrap().message_id = 701;
    dispatch(&e, &again, AT + 1).await?;
    pump(&e, AT + 1).await?;
    assert_eq!(api.calls("sendMessage", 1).len(), 1);
    let group = api.calls("sendMessage", GROUP);
    assert_eq!(group.len(), 1, "{group:?}");
    let button = &group[0]["reply_markup"]["inline_keyboard"][0][0];
    assert_eq!(
        button["url"],
        format!("https://t.me/test_bot?start=manage_{GROUP}")
    );
    assert!(!group[0]["text"].as_str().unwrap().contains("已私訊"));
    let prefix = format!("{}:update:701:", e.tenant);
    assert_eq!(state(&e, &format!("{prefix}0000")).await?, "failed");
    assert_eq!(state(&e, &format!("{prefix}0001")).await?, "cancelled");
    assert_eq!(state(&e, &format!("{prefix}0000:reject")).await?, "done");
    let pending: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND state IN ('pending','running')"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(pending, 0);

    // The group notice never carries the internal fallback marker.
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(_, body)| body.get("_on_reject").is_none())
    );
    Ok(())
}

#[tokio::test]
async fn premium_emoji_rejected_by_the_platform_is_resent_plain_once() -> Result<()> {
    let (e, api) = setup().await?;
    let effect = Effect::new(
        "sendMessage",
        json!({"chat_id":42,"text":"<tg-emoji emoji-id=\"5447644880824181073\">⚠️</tg-emoji> 提示","parse_mode":"HTML",
            "reply_markup":{"inline_keyboard":[[{"text":"群名片","callback_data":"m:1:card","icon_custom_emoji_id":"6059834826112901364"}]]}}),
    );
    enqueue(&e, "premium", &effect, AT).await?;
    api.fail("sendMessage", 42, false);
    *api.reject_code.lock().unwrap() = 400;
    pump(&e, AT).await?;
    let sends = api.calls("sendMessage", 42);
    // First attempt carried the premium emoji; the single retry was plain.
    assert_eq!(sends.len(), 2, "{sends:?}");
    assert_eq!(
        sends[0]["reply_markup"]["inline_keyboard"][0][0]["icon_custom_emoji_id"],
        "6059834826112901364"
    );
    assert_eq!(sends[1]["text"], "⚠️ 提示");
    assert_eq!(
        sends[1]["reply_markup"]["inline_keyboard"][0][0]["text"],
        "🪪 群名片"
    );
    assert!(
        sends[1]["reply_markup"]["inline_keyboard"][0][0]
            .get("icon_custom_emoji_id")
            .is_none()
    );
    assert_eq!(
        state(&e, &format!("{}:premium:plain", e.tenant)).await?,
        "failed"
    );
    // A 403 (blocked, not an emoji problem) gets no plain retry.
    api.calls.lock().unwrap().clear();
    *api.reject_code.lock().unwrap() = 403;
    enqueue(&e, "premium2", &effect, AT).await?;
    pump(&e, AT).await?;
    assert_eq!(api.calls("sendMessage", 42).len(), 1);
    Ok(())
}

/// The group /manage flow of `rejected_private_menu_…`: the creator (1) of
/// GROUP asks for the menu in the group; returns the jobs' id prefix.
async fn manage_from_group(e: &Engine, update: i64) -> Result<String> {
    let command: Update = serde_json::from_value(
        json!({"update_id":update,"message":{"message_id":update,"date":AT,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"from":{"id":1,"first_name":"Admin"},"text":"/manage"}}),
    )?;
    dispatch(e, &command, AT).await?;
    pump(e, AT).await?;
    Ok(format!("{}:update:{update}:", e.tenant))
}
async fn creator_bound(e: &Engine, api: &Api) -> Result<()> {
    api.members
        .lock()
        .unwrap()
        .insert((GROUP, 1), json!({"status":"creator","user":{"id":1}}));
    e.bind(GROUP, 1).await
}
async fn jobs_where(e: &Engine, clause: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(&e.db.sql(&format!(
        "SELECT id FROM jobs WHERE tenant=? AND {clause} ORDER BY id"
    )))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}

/// R22/R28 (09-28): an owner without Premium. The private menu with premium
/// emoji is rejected (400) and resent plain; the plain copy takes the
/// original's place, so the group gets only the "sent privately" notice.
#[tokio::test]
async fn premium_rejection_of_a_group_triggered_menu_resends_plain_and_keeps_the_notice()
-> Result<()> {
    let (e, api) = setup().await?;
    creator_bound(&e, &api).await?;
    *api.premium_code.lock().unwrap() = 400;
    let prefix = manage_from_group(&e, 710).await?;
    let private = api.calls("sendMessage", 1);
    assert_eq!(private.len(), 2, "{private:?}");
    assert!(gouer::bot::emoji::has_premium(&private[0]));
    assert!(!gouer::bot::emoji::has_premium(&private[1]));
    assert!(private[1]["reply_markup"]["inline_keyboard"].is_array());
    let group = api.calls("sendMessage", GROUP);
    assert_eq!(group.len(), 1, "{group:?}");
    assert!(group[0].get("reply_markup").is_none());
    assert!(group[0]["text"].as_str().unwrap().contains("私訊"));
    assert_eq!(state(&e, &format!("{prefix}0000")).await?, "failed");
    assert_eq!(state(&e, &format!("{prefix}0000:plain")).await?, "done");
    assert_eq!(state(&e, &format!("{prefix}0001")).await?, "done");
    assert!(jobs_where(&e, "id LIKE '%:reject'").await?.is_empty());
    assert!(
        jobs_where(&e, "state IN ('pending','running')")
            .await?
            .is_empty()
    );
    Ok(())
}

/// The plain resend itself refused with 403 (the owner never opened a chat
/// with the bot): the group gets the deep-link fallback once, no notice.
#[tokio::test]
async fn a_blocked_chat_after_the_plain_resend_gets_the_group_fallback_once() -> Result<()> {
    let (e, api) = setup().await?;
    creator_bound(&e, &api).await?;
    *api.premium_code.lock().unwrap() = 400;
    api.fail("sendMessage", 1, false);
    let prefix = manage_from_group(&e, 720).await?;
    let group = api.calls("sendMessage", GROUP);
    assert_eq!(group.len(), 1, "{group:?}");
    assert_eq!(
        group[0]["reply_markup"]["inline_keyboard"][0][0]["url"],
        format!("https://t.me/test_bot?start=manage_{GROUP}")
    );
    assert!(!group[0]["text"].as_str().unwrap().contains("已私訊"));
    assert_eq!(state(&e, &format!("{prefix}0000")).await?, "failed");
    assert_eq!(state(&e, &format!("{prefix}0000:plain")).await?, "failed");
    assert_eq!(state(&e, &format!("{prefix}0001")).await?, "cancelled");
    assert_eq!(
        state(&e, &format!("{prefix}0000:plain:reject")).await?,
        "done"
    );
    assert_eq!(
        jobs_where(&e, "id LIKE '%:reject'").await?,
        vec![format!("{prefix}0000:plain:reject")]
    );
    Ok(())
}

/// A rejection that is neither premium emoji nor a refusing chat (a
/// malformed request): logged, no fallback in the group, the notice dropped.
#[tokio::test]
async fn a_rejection_other_than_blocked_sends_no_group_fallback() -> Result<()> {
    let (e, api) = setup().await?;
    creator_bound(&e, &api).await?;
    *api.reject_code.lock().unwrap() = 400;
    api.fail("sendMessage", 1, false);
    let prefix = manage_from_group(&e, 730).await?;
    // The premium send and its plain copy were both refused.
    assert_eq!(api.calls("sendMessage", 1).len(), 2);
    assert!(api.calls("sendMessage", GROUP).is_empty());
    assert_eq!(state(&e, &format!("{prefix}0000:plain")).await?, "failed");
    assert_eq!(state(&e, &format!("{prefix}0001")).await?, "cancelled");
    assert!(jobs_where(&e, "id LIKE '%:reject'").await?.is_empty());
    Ok(())
}

/// An old menu button in the group: the menu goes to private chat (plain,
/// after the premium rejection); the group sees nothing, the toast says so.
#[tokio::test]
async fn premium_rejection_after_a_group_button_sends_no_fallback() -> Result<()> {
    let (e, api) = setup().await?;
    creator_bound(&e, &api).await?;
    *api.premium_code.lock().unwrap() = 400;
    let click: Update = serde_json::from_value(
        json!({"update_id":740,"callback_query":{"id":"old-menu","from":{"id":1,"first_name":"Admin"},"data":format!("manage:{GROUP}"),"message":{"message_id":55,"date":AT,"chat":{"id":GROUP,"type":"supergroup","title":"測試群"},"from":{"id":99,"is_bot":true,"first_name":"Bot"},"text":"menu"}}}),
    )?;
    dispatch(&e, &click, AT).await?;
    pump(&e, AT).await?;
    let private = api.calls("sendMessage", 1);
    assert_eq!(private.len(), 2, "{private:?}");
    assert!(!gouer::bot::emoji::has_premium(&private[1]));
    assert!(private[1]["reply_markup"]["inline_keyboard"].is_array());
    assert!(api.calls("sendMessage", GROUP).is_empty());
    let toast = api.calls("answerCallbackQuery", 0);
    assert_eq!(toast.len(), 1, "{toast:?}");
    assert!(toast[0]["text"].as_str().unwrap().contains("私訊"));
    assert!(jobs_where(&e, "id LIKE '%:reject'").await?.is_empty());
    assert!(
        jobs_where(&e, "state IN ('pending','running')")
            .await?
            .is_empty()
    );
    Ok(())
}
