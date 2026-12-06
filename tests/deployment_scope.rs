use async_trait::async_trait;
use gouer::{
    access::{Access, ScopedApi},
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    content::{
        library,
        message::Content,
        schedule::{Announcement, Schedule},
    },
    db::{Database, now},
    ingress,
    model::{Effect, Update},
    runtime,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

async fn database() -> Database {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await
    .unwrap();
    db.migrate().await.unwrap();
    db
}
fn tenant() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn bot_id() -> i64 {
    (u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().unwrap())
        % 4_000_000_000_000_000
        + 1) as i64
}
fn policy() -> Access {
    Access::restricted([-1001], [42]).unwrap()
}
fn event(id: i64, chat: i64, text: &str) -> Value {
    json!({"update_id":id,"message":{"message_id":id,"date":now(),"chat":{"id":chat,"type":if chat<0{"supergroup"}else{"private"},"title":"Test"},"from":{"id":42,"is_bot":false,"first_name":"Test"},"text":text}})
}
fn callback(id: i64, chat: i64, data: &str) -> Value {
    json!({"update_id":id,"callback_query":{"id":format!("q{id}"),"from":{"id":42,"first_name":"Test"},"message":event(id,chat,"")["message"],"data":data}})
}
struct FakeApi {
    bot_id: i64,
    calls: Mutex<Vec<(String, Value)>>,
    batches: Mutex<VecDeque<Value>>,
    webhook: bool,
    failure: bool,
    durable: Option<(Database, String)>,
}
impl Default for FakeApi {
    fn default() -> Self {
        Self {
            bot_id: bot_id(),
            calls: Mutex::new(vec![]),
            batches: Mutex::new(VecDeque::new()),
            webhook: false,
            failure: false,
            durable: None,
        }
    }
}
#[async_trait]
impl BotApi for FakeApi {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        match method {
            "getMe" => Ok(json!({"id":self.bot_id,"is_bot":true,"username":"test_bot"})),
            "getWebhookInfo" => {
                Ok(json!({"url":if self.webhook{"https://example.invalid/webhook"}else{""}}))
            }
            "getUpdates" => {
                assert!(body.get("allowed_updates").is_none());
                assert!(body["offset"].as_i64().unwrap() >= 0);
                if let Some((db, tenant)) = &self.durable {
                    let cursor = ingress::offset(db, tenant).await.unwrap();
                    assert_eq!(body["offset"], cursor);
                    if cursor > 0 {
                        let saved: i64 = sqlx::query_scalar(&db.sql(
                            "SELECT COUNT(*) FROM update_archive WHERE tenant=? AND update_id=?",
                        ))
                        .bind(tenant)
                        .bind(cursor - 1)
                        .fetch_one(&db.pool)
                        .await
                        .unwrap();
                        assert_eq!(saved, 1, "acknowledgement preceded durable preservation");
                    }
                }
                if self.failure && self.batches.lock().unwrap().is_empty() {
                    return Err(ApiError::Transport);
                }
                Ok(self
                    .batches
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(json!([])))
            }
            "getChatMember" => Ok(
                json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"can_manage_chat":true}),
            ),
            "getChat" => Ok(
                json!({"id":body["chat_id"],"type":"supergroup","title":"Test","permissions":{"can_send_messages":true}}),
            ),
            _ => Ok(json!({"message_id":7})),
        }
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
async fn engine() -> (Engine, Arc<FakeApi>) {
    let db = database().await;
    let tenant = tenant();
    let inner = Arc::new(FakeApi::default());
    let access = policy();
    let api = Arc::new(ScopedApi::new(
        inner.clone(),
        db.clone(),
        tenant.clone(),
        access.clone(),
    ));
    (
        Engine {
            db,
            api,
            tenant,
            access,
            identity: None,
            gate: Arc::default(),
            lookups: Arc::default(),
            ai: Arc::default(),
            bot_id: 99,
            username: "test_bot".into(),
        },
        inner,
    )
}
async fn count(db: &Database, tenant: &str, table: &str) -> i64 {
    sqlx::query_scalar(&db.sql(&format!("SELECT COUNT(*) FROM {table} WHERE tenant=?")))
        .bind(tenant)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

#[test]
fn scope_configuration_requires_explicit_targets_or_explicit_all() {
    assert!(!Access::default().chat(-1001));
    assert!(Access::default().validate_polling().is_err());
    assert!(Access::all().validate_polling().is_ok());
    assert!(policy().validate_polling().is_ok());
    let a = Access::parse("restricted", "-1001, -1002", "42").unwrap();
    assert!(a.chat(-1001) && a.chat(-1002) && a.chat(42));
    assert!(!a.chat(-1003) && !a.chat(43) && !a.chat(0));
    for (m, c, u) in [
        ("restricted", "@public", ""),
        ("restricted", "42", ""),
        ("restricted", "", "-2"),
        ("all", "-1", ""),
        ("managed", "-1", ""),
        ("managed", "", "42"),
        ("typo", "", ""),
    ] {
        assert!(Access::parse(m, c, u).is_err());
    }
    assert!(Access::parse("all", "", "").unwrap().chat(-999));
}

#[test]
fn managed_access_admits_new_groups_and_private_users_but_keeps_protocol_boundaries() {
    let access = Access::parse("managed", "", "").unwrap();
    assert!(access.validate_polling().is_ok());
    assert!(!access.unrestricted());
    assert!(!access.chat(0));
    for chat in [-1001, -9000, 42, 87] {
        let mut raw = event(1, chat, "/bind");
        if chat > 0 {
            raw["message"]["from"]["id"] = json!(chat);
        }
        assert!(access.update(&raw));
        assert!(access.request("sendMessage", &json!({"chat_id":chat,"text":"menu"})));
        raw["message"]["successful_payment"] = json!({"invoice_payload":"unrelated"});
        assert!(!access.update(&raw));
    }
    let mut wrong_private = event(2, 42, "/start");
    wrong_private["message"]["from"]["id"] = json!(87);
    assert!(!access.update(&wrong_private));
    // Inline publishing of a member's own materials: allowed here (09-26
    // operator decision), still closed in the restricted profile.
    assert!(access.update(&json!({"update_id":3,"inline_query":{"id":"q","from":{"id":42}}})));
    assert!(access.request("answerInlineQuery", &json!({"inline_query_id":"q"})));
    let restricted = Access::parse("restricted", "-1001", "42").unwrap();
    assert!(!restricted.update(&json!({"update_id":3,"inline_query":{"id":"q","from":{"id":42}}})));
    assert!(!restricted.request("answerInlineQuery", &json!({"inline_query_id":"q"})));
    // Channel identities are never banned by the bot (09-28 使用者逐項核對:
    // they are left to the group's people), in scope or not.
    let channel = json!({"chat_id":-1001,"sender_chat_id":-1_002_222_333_444_i64});
    for method in ["banChatSenderChat", "unbanChatSenderChat"] {
        assert!(!access.request(method, &channel), "{method}");
        assert!(!restricted.request(method, &channel), "{method}");
    }
    // A public chat is read by its @name only to tell whether `警告 @name`
    // names a channel identity (09-28): getChat with that alone; restricted
    // stays within its listed chats.
    assert!(access.request("getChat", &json!({"chat_id":"@OurNews"})));
    assert!(!restricted.request("getChat", &json!({"chat_id":"@OurNews"})));
    for body in [
        json!({"chat_id":"@abc"}),
        json!({"chat_id":"@has space"}),
        json!({"chat_id":"OurNews"}),
        json!({"chat_id":"@OurNews","user_id":42}),
        json!({"chat_id":0}),
    ] {
        assert!(!access.request("getChat", &body), "{body}");
    }
    for method in ["getChatMember", "sendMessage", "getChatAdministrators"] {
        assert!(
            !access.request(method, &json!({"chat_id":"@OurNews"})),
            "{method}"
        );
    }
    // AI 助手's "typing…" (09-28): in scope only, never by @name.
    assert!(access.request(
        "sendChatAction",
        &json!({"chat_id":-1001,"action":"typing"})
    ));
    assert!(!access.request(
        "sendChatAction",
        &json!({"chat_id":"@OurNews","action":"typing"})
    ));
    assert!(restricted.request(
        "sendChatAction",
        &json!({"chat_id":-1001,"action":"typing"})
    ));
    assert!(!restricted.request(
        "sendChatAction",
        &json!({"chat_id":-2002,"action":"typing"})
    ));
    // 設我為管理員 (11-15 補六十八): a group in scope only, never by @name.
    let promote = json!({"chat_id":-1001,"user_id":42,"can_manage_chat":true});
    assert!(access.request("promoteChatMember", &promote));
    assert!(restricted.request("promoteChatMember", &promote));
    assert!(!restricted.request("promoteChatMember", &json!({"chat_id":-2002,"user_id":42})));
    assert!(!access.request(
        "promoteChatMember",
        &json!({"chat_id":"@OurNews","user_id":42})
    ));
    assert!(!access.update(&json!({"update_id":4,"future":true})));
    assert!(!access.request("sendInvoice", &json!({"chat_id":42})));
    assert!(!access.request("deleteWebhook", &json!({})));
    assert!(!access.request("sendMessage", &json!({"chat_id":"@unknown"})));
}

#[tokio::test]
async fn enabling_managed_access_admits_fresh_bind_commands_without_replaying_quarantine() {
    let db = database().await;
    let tenant = tenant();
    ingress::bind_bot(&db, &tenant, bot_id()).await.unwrap();
    let old = event(1, -1002, "/bind");
    ingress::store_batch(&db, &tenant, &json!([old]), 10000, Some(&policy()))
        .await
        .unwrap();
    let batch = json!([old, event(2, -1002, "/bind"), event(3, -1003, "/bind")]);
    ingress::store_batch(&db, &tenant, &batch, 20000, Some(&Access::managed()))
        .await
        .unwrap();
    let states: Vec<(i64, String)> =
        sqlx::query_as(&db.sql(
            "SELECT update_id,disposition FROM update_archive WHERE tenant=? ORDER BY update_id",
        ))
        .bind(&tenant)
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        states,
        vec![
            (1, "quarantined".into()),
            (2, "pending".into()),
            (3, "pending".into())
        ]
    );
    assert_eq!(count(&db, &tenant, "inbox").await, 2);
    assert_eq!(ingress::offset(&db, &tenant).await.unwrap(), 4);
}

#[test]
fn membership_edits_and_opaque_callbacks_require_a_known_destination() {
    let a = policy();
    for kind in ["chat_member", "my_chat_member", "chat_join_request"] {
        for chat in [-1001, -1002] {
            let raw = json!({"update_id":1,kind:{"chat":{"id":chat,"type":"supergroup"},"from":{"id":77}}});
            assert_eq!(a.update(&raw), chat == -1001);
        }
    }
    let edited = json!({"update_id":2,"edited_message":event(1,-1001,"edited")["message"]});
    assert!(a.update(&edited));
    assert!(
        a.update(&serde_json::to_value(serde_json::from_value::<Update>(edited).unwrap()).unwrap())
    );
    assert!(!a.update(&json!({"update_id":3,"callback_query":{"id":"x","from":{"id":42},"inline_message_id":"opaque"}})));
    let mut wrong = event(4, 42, "private");
    wrong["message"]["from"]["id"] = json!(43);
    assert!(!a.update(&wrong));
    let mut ambiguous = event(5, -1001, "group");
    ambiguous["chat_member"] = json!({"chat":{"id":-1002,"type":"group"}});
    assert!(!a.update(&ambiguous));
}

#[tokio::test]
async fn capture_cursor_raw_evidence_and_callback_permit_survive_database_reopen() {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite:///private/tmp/gouer-capture-test-{}.sqlite?mode=rwc",
            tenant()
        )
    });
    let db = Database::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    let t = tenant();
    let bot = bot_id();
    ingress::bind_bot(&db, &t, bot).await.unwrap();
    let raw = callback(12, -1001, "groups:0");
    ingress::capture_batch(&db, &t, &json!([raw]), 100000)
        .await
        .unwrap();
    policy().permit_callback(&db, &t, &raw, 100).await.unwrap();
    db.pool.close().await;
    let reopened = Database::connect(&url).await.unwrap();
    ingress::bind_bot(&reopened, &t, bot).await.unwrap();
    assert_eq!(ingress::offset(&reopened, &t).await.unwrap(), 13);
    assert_eq!(count(&reopened, &t, "update_archive").await, 1);
    assert_eq!(count(&reopened, &t, "inbox").await, 0);
    assert!(
        policy()
            .authorize(
                &reopened,
                &t,
                "answerCallbackQuery",
                &json!({"callback_query_id":"q12"}),
                101
            )
            .await
            .unwrap()
    );
    let api = FakeApi {
        bot_id: bot,
        durable: Some((reopened.clone(), t.clone())),
        ..Default::default()
    };
    assert!(
        ingress::capture(&reopened, &api, &t, 1)
            .await
            .unwrap()
            .caught_up
    );
    reopened.pool.close().await;
}

#[tokio::test]
async fn archive_preserves_unknown_fields_and_never_activates_capture_on_replay() {
    let db = database().await;
    let t = tenant();
    let bot = bot_id();
    ingress::bind_bot(&db, &t, bot).await.unwrap();
    let raw = json!({"update_id":8,"future_type":{"unknown":"preserved","chat":{"id":-1001}}});
    assert_eq!(
        ingress::capture_batch(&db, &t, &json!([raw]), 12000)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        ingress::store_batch(&db, &t, &json!([raw]), 15000, Some(&Access::all()))
            .await
            .unwrap(),
        0
    );
    let (body, state, millis): (String, String, i64) = sqlx::query_as(
        &db.sql("SELECT body,disposition,received_at_ms FROM update_archive WHERE tenant=?"),
    )
    .bind(&t)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), raw);
    assert_eq!((state.as_str(), millis), ("captured", 12000));
    assert_eq!(count(&db, &t, "inbox").await, 0);
    assert_eq!(ingress::offset(&db, &t).await.unwrap(), 9);
    assert!(ingress::bind_bot(&db, &t, bot + 1).await.is_err());
    assert!(ingress::bind_bot(&db, &tenant(), bot).await.is_err());
}

#[tokio::test]
async fn invalid_or_conflicting_batch_does_not_advance_or_partially_preserve() {
    let db = database().await;
    let t = tenant();
    ingress::bind_bot(&db, &t, bot_id()).await.unwrap();
    let first = event(10, -1001, "original");
    ingress::capture_batch(&db, &t, &json!([first]), 10000)
        .await
        .unwrap();
    for bad in [
        json!([event(11,-1001,"new"),{"update_id":"bad"}]),
        json!([
            event(9, -1001, "would insert first"),
            event(10, -1001, "changed")
        ]),
        json!([{"update_id":i64::MAX}]),
        json!([event(12, -1001, "one"), event(12, -1001, "two")]),
    ] {
        assert!(ingress::capture_batch(&db, &t, &bad, 20000).await.is_err());
    }
    assert_eq!(ingress::offset(&db, &t).await.unwrap(), 11);
    assert_eq!(count(&db, &t, "update_archive").await, 1);
}

#[tokio::test]
async fn bounded_capture_acknowledges_only_saved_events_and_makes_no_effect_calls() {
    let db = database().await;
    let t = tenant();
    let api = FakeApi {
        batches: Mutex::new(VecDeque::from([
            json!([event(100, -1002, "old")]),
            json!([event(101, -1001, "test")]),
            json!([]),
        ])),
        durable: Some((db.clone(), t.clone())),
        ..Default::default()
    };
    let summary = ingress::capture(&db, &api, &t, 20).await.unwrap();
    assert_eq!(
        (
            summary.batches,
            summary.stored,
            summary.caught_up,
            summary.durable_next_offset
        ),
        (3, 2, true, 102)
    );
    assert_eq!(summary.groups.len(), 2);
    assert_eq!(count(&db, &t, "inbox").await, 0);
    assert_eq!(count(&db, &t, "jobs").await, 0);
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(m, _)| matches!(m.as_str(), "getMe" | "getWebhookInfo" | "getUpdates"))
    );
}

#[tokio::test]
async fn capture_preserves_cursor_on_failure_and_resumes_without_reactivation() {
    let db = database().await;
    let t = tenant();
    let api = FakeApi {
        batches: Mutex::new(VecDeque::from([json!([event(3, -1001, "safe")])])),
        failure: true,
        ..Default::default()
    };
    assert!(ingress::capture(&db, &api, &t, 3).await.is_err());
    assert_eq!(ingress::offset(&db, &t).await.unwrap(), 4);
    assert_eq!(count(&db, &t, "update_archive").await, 1);
    let retry = FakeApi {
        bot_id: api.bot_id,
        durable: Some((db.clone(), t.clone())),
        ..Default::default()
    };
    assert!(
        ingress::capture(&db, &retry, &t, 1)
            .await
            .unwrap()
            .caught_up
    );
    let offsets: Vec<_> = retry
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "getUpdates")
        .map(|(_, b)| b["offset"].clone())
        .collect();
    assert_eq!(offsets, vec![json!(4)]);
}

#[tokio::test]
async fn capture_refuses_webhook_and_live_lease_without_changing_platform_configuration() {
    let db = database().await;
    let t = tenant();
    let webhook = FakeApi {
        webhook: true,
        ..Default::default()
    };
    assert!(ingress::capture(&db, &webhook, &t, 1).await.is_err());
    assert_eq!(count(&db, &t, "bot_sources").await, 0);
    let api = FakeApi::default();
    db.acquire_lease(&format!("telegram:{}", api.bot_id), "other", now(), 90)
        .await
        .unwrap();
    assert!(ingress::capture(&db, &api, &t, 1).await.is_err());
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "getUpdates")
    );
}

#[tokio::test]
async fn mixed_ingress_preserves_every_event_but_only_admits_scoped_supported_payloads() {
    let db = database().await;
    let t = tenant();
    ingress::bind_bot(&db, &t, bot_id()).await.unwrap();
    let mut paid = event(6, 42, "");
    paid["message"]["successful_payment"] = json!({"invoice_payload":"old-order"});
    let batch = json!([event(1,-1001,"allowed"),event(2,-1002,"outside"),event(3,42,"allowed private"),event(4,43,"outside private"),{"update_id":5,"inline_query":{"id":"x","from":{"id":42},"query":""}},paid,{"update_id":7,"future":true}, {"update_id":8,"message":{"chat":{"id":-1001,"type":"group"}}}]);
    ingress::store_batch(&db, &t, &batch, 10000, Some(&policy()))
        .await
        .unwrap();
    assert_eq!(count(&db, &t, "update_archive").await, 8);
    assert_eq!(count(&db, &t, "inbox").await, 2);
    let states: Vec<String> = sqlx::query_scalar(
        &db.sql("SELECT disposition FROM update_archive WHERE tenant=? ORDER BY update_id"),
    )
    .bind(&t)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        states,
        vec![
            "pending",
            "quarantined",
            "pending",
            "quarantined",
            "quarantined",
            "quarantined",
            "quarantined",
            "unsupported"
        ]
    );
}

#[tokio::test]
async fn rejected_group_events_and_old_private_buttons_do_not_mutate_group_data() {
    let (engine, api) = engine().await;
    for raw in [
        event(1, -1002, "/bind"),
        json!({"update_id":2,"chat_join_request":{"chat":{"id":-1002,"type":"supergroup"},"from":{"id":42},"date":now()}}),
    ] {
        let update: Update = serde_json::from_value(raw).unwrap();
        assert!(engine.handle(&update, now()).await.unwrap().is_empty());
    }
    for data in [
        "v:-1002:42:old:0",
        "manage:-1002",
        "s:-1002:night:enabled:true",
        "new:kw:-1002",
    ] {
        let update = serde_json::from_value(callback(3, 42, data)).unwrap();
        assert!(engine.handle(&update, now()).await.is_err());
    }
    assert!(api.calls.lock().unwrap().is_empty());
    for table in ["chats", "settings", "verifications", "jobs", "points"] {
        assert_eq!(count(&engine.db, &engine.tenant, table).await, 0);
    }
}

#[tokio::test]
async fn scoped_api_checks_destinations_uploads_nested_targets_and_unscoped_methods() {
    let (engine, inner) = engine().await;
    for (method, body) in [
        ("sendMessage", json!({"chat_id":-1002,"text":"blocked"})),
        ("sendMessage", json!({"chat_id":"@public","text":"blocked"})),
        (
            "sendMessage",
            json!({"chat_id":-1001,"reply_parameters":{"chat_id":-1002,"message_id":1}}),
        ),
        (
            "sendMessage",
            json!({"chat_id":42,"_verification":{"chat":-1002}}),
        ),
        (
            "editMessageText",
            json!({"inline_message_id":"opaque","text":"blocked"}),
        ),
        ("setWebhook", json!({"url":"https://example.invalid"})),
        (
            "answerInlineQuery",
            json!({"inline_query_id":"opaque","results":[]}),
        ),
        ("sendInvoice", json!({"chat_id":42})),
        ("unknownMethod", json!({"chat_id":-1001})),
        ("getChatMember", json!({"chat_id":-1002,"user_id":42})),
    ] {
        assert!(matches!(
            engine.api.call(method, body).await,
            Err(ApiError::ScopeDenied)
        ));
    }
    assert!(matches!(
        engine
            .api
            .upload(
                "sendPhoto",
                "photo",
                vec![1],
                "photo.png",
                json!({"chat_id":-1002})
            )
            .await,
        Err(ApiError::ScopeDenied)
    ));
    assert!(inner.calls.lock().unwrap().is_empty());
    engine
        .api
        .call("sendMessage", json!({"chat_id":-1001,"text":"allowed"}))
        .await
        .unwrap();
    assert_eq!(inner.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn callback_replies_require_received_allowed_event_and_do_not_outlive_scope_or_expiry() {
    let (engine, inner) = engine().await;
    let at = now();
    let body = json!({"callback_query_id":"q1"});
    assert!(matches!(
        engine.api.call("answerCallbackQuery", body.clone()).await,
        Err(ApiError::ScopeDenied)
    ));
    engine
        .access
        .permit_callback(
            &engine.db,
            &engine.tenant,
            &callback(1, -1001, "groups:0"),
            at,
        )
        .await
        .unwrap();
    engine
        .api
        .call("answerCallbackQuery", body.clone())
        .await
        .unwrap();
    assert_eq!(inner.calls.lock().unwrap().len(), 1);
    assert!(
        !engine
            .access
            .authorize(
                &engine.db,
                &engine.tenant,
                "answerCallbackQuery",
                &body,
                at + 900
            )
            .await
            .unwrap()
    );
    assert!(
        !Access::default()
            .authorize(&engine.db, &engine.tenant, "answerCallbackQuery", &body, at)
            .await
            .unwrap()
    );
    engine
        .access
        .permit_callback(
            &engine.db,
            &engine.tenant,
            &callback(1, -1001, "groups:0"),
            at + 899,
        )
        .await
        .unwrap();
    assert!(
        !engine
            .access
            .authorize(
                &engine.db,
                &engine.tenant,
                "answerCallbackQuery",
                &body,
                at + 900
            )
            .await
            .unwrap()
    );
    engine
        .access
        .permit_callback(
            &engine.db,
            &engine.tenant,
            &callback(2, -1002, "groups:0"),
            at,
        )
        .await
        .unwrap();
    assert!(
        !engine
            .access
            .authorize(
                &engine.db,
                &engine.tenant,
                "answerCallbackQuery",
                &json!({"callback_query_id":"q2"}),
                at
            )
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn old_jobs_and_allowed_job_with_other_destination_are_quarantined_before_any_effect() {
    let (engine, inner) = engine().await;
    let at = now();
    for (suffix, chat, kind, body) in [
        (
            "outside",
            -1002,
            "telegram",
            serde_json::to_value(Effect::message(-1002, "old")).unwrap(),
        ),
        (
            "forward",
            -1001,
            "telegram",
            serde_json::to_value(Effect::message(-1002, "old")).unwrap(),
        ),
        (
            "local",
            -1002,
            "verify_timeout",
            json!({"user":42,"nonce":"old"}),
        ),
        (
            "opaque",
            0,
            "telegram",
            json!({"method":"answerCallbackQuery","body":{"callback_query_id":"unknown"}}),
        ),
    ] {
        engine
            .db
            .enqueue(
                &format!("{}:{suffix}", engine.tenant),
                &engine.scope(chat),
                kind,
                &body,
                at,
            )
            .await
            .unwrap();
    }
    while let Some(job) = engine.db.claim_job(&engine.tenant, at).await.unwrap() {
        runtime::execute_job_at(&engine, &job, at).await.unwrap();
    }
    let states: Vec<String> =
        sqlx::query_scalar(&engine.db.sql("SELECT state FROM jobs WHERE tenant=?"))
            .bind(&engine.tenant)
            .fetch_all(&engine.db.pool)
            .await
            .unwrap();
    assert_eq!(states.len(), 4);
    assert!(states.iter().all(|s| s == "quarantined"));
    assert!(inner.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn scheduler_does_not_advance_excluded_announcements_or_starve_allowed_group() {
    let (engine, inner) = engine().await;
    let at = now();
    let item = Announcement {
        id: "placeholder".into(),
        enabled: true,
        content: Content {
            text: "scheduled".into(),
            ..Default::default()
        },
        schedule: Schedule::Once { at: at - 10 },
        delete_previous: false,
        delete_previous_delay: 0,
        pin: false,
        window: None,
        starts_at: 0,
        ends_at: 0,
    };
    for i in 0..102 {
        let chat = if i == 101 { -1001 } else { -1002 };
        let record = library::create(
            &engine.db,
            &engine.scope(chat),
            "ann",
            42,
            &format!("a{i}"),
            at - 100,
        )
        .await
        .unwrap();
        let mut body = serde_json::to_value(&item).unwrap();
        body["title"] = json!(format!("Scheduled {i}"));
        library::save(&engine.db, &record, body, "active", 42, at - 100)
            .await
            .unwrap();
    }
    runtime::schedule_once(&engine, at).await.unwrap();
    assert_eq!(count(&engine.db, &engine.tenant, "jobs").await, 1);
    let unchanged:i64=sqlx::query_scalar(&engine.db.sql("SELECT COUNT(*) FROM content_library WHERE tenant=? AND chat_id=-1002 AND last_run_at=0 AND next_due_at>0"))
        .bind(&engine.tenant).fetch_one(&engine.db.pool).await.unwrap();
    assert_eq!(unchanged, 101);
    assert!(inner.calls.lock().unwrap().is_empty());
}
