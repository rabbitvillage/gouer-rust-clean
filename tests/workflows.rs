use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    content::message::{Content, Keyword},
    db::Database,
    engagement::{lottery, points},
    model::Update,
    moderation::rules,
    payments::{self, Product, Provider, Receipt},
    runtime::execute_job,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    fail_send: bool,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> std::result::Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        match method {
            "getChatMember" => Ok(if matches!(body["user_id"].as_i64(), Some(1 | 99)) {
                json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true})
            } else {
                json!({"status":"member"})
            }),
            "getChat" => Ok(
                json!({"id":body["chat_id"],"type":"supergroup","title":"Test group","permissions":{"can_send_messages":true,"can_send_photos":false}}),
            ),
            "setChatPermissions" => Ok(json!(true)),
            "getChatAdministrators" => Ok(json!([{"status":"creator","user":{"id":1}}])),
            "sendMessage" if self.fail_send => Err(ApiError::Transport),
            _ => Ok(json!({"message_id":123})),
        }
    }
    async fn upload(
        &self,
        method: &str,
        _field: &str,
        _bytes: Vec<u8>,
        _filename: &str,
        body: Value,
    ) -> std::result::Result<Value, ApiError> {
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
async fn setup() -> (Engine, Arc<Api>) {
    bot_owner();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await
    .unwrap();
    db.migrate().await.unwrap();
    let api = Arc::new(Api::default());
    (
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
    )
}
fn update(text: &str, edit: bool) -> Update {
    let mut update = json!({"update_id":10});
    update[if edit { "edited_message" } else { "message" }] = json!({"message_id":1,"date":1800000000,"chat":{"id":-1001,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":text});
    serde_json::from_value(update).unwrap()
}
#[tokio::test]
async fn blocked_content_never_replies_or_credits_even_on_edit() -> Result<()> {
    let (engine, _) = setup().await;
    let s = engine.scope(-1001);
    engine
        .db
        .put_settings(
            &s,
            "words",
            &rules::WordsSettings {
                enabled: true,
                words: vec!["spam".into()],
                ..Default::default()
            },
        )
        .await?;
    engine
        .db
        .put_settings(
            &s,
            "points",
            &points::Settings {
                enabled: true,
                ..Default::default()
            },
        )
        .await?;
    engine
        .db
        .put_settings(
            &s,
            "keywords",
            &vec![Keyword {
                id: "k".into(),
                enabled: true,
                keywords: vec!["spam".into()],
                content: Content {
                    text: "must not send".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
        )
        .await?;
    for edited in [false, true] {
        let effects = engine.handle(&update("spam", edited), 1800000000).await?;
        // The removal, and 違禁詞's private notice to the sender (10-02):
        // nothing is said in the group.
        assert_eq!(effects.len(), 2);
        assert_eq!(effects[0].method, "deleteMessage");
        assert_eq!(effects[1].method, "sendMessage");
        assert_eq!(effects[1].body["chat_id"], 42);
        assert!(
            !effects[1].body["text"]
                .as_str()
                .unwrap()
                .contains("must not send")
        );
    }
    assert_eq!(points::balance(&engine.db, &s, 42).await?, 0);
    Ok(())
}
#[tokio::test]
async fn forged_management_callback_rechecks_target_permissions() -> Result<()> {
    let (engine, api) = setup().await;
    let update: Update = serde_json::from_value(
        json!({"update_id":20,"callback_query":{"id":"c","from":{"id":42,"first_name":"Member"},"data":"f:-1009:spam:enabled","message":{"message_id":2,"date":1,"chat":{"id":42,"type":"private"}}}}),
    )?;
    assert!(engine.handle(&update, 1000).await.is_err());
    assert!(
        engine
            .db
            .settings::<Value>(&engine.scope(-1009), "spam")
            .await?
            .is_null()
    );
    // Someone on no list is refused after one question to the platform:
    // whether they created the group (11-11, a group's creator operates it;
    // 10-10 to 11-11 none was asked). Their administrator rank is never
    // asked for.
    let asked = api
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, b)| m == "getChatMember" && b["chat_id"] == -1009)
        .count();
    assert_eq!(asked, 1);
    Ok(())
}
#[tokio::test]
async fn payment_duplicate_and_notification_failure_cannot_extend_twice() -> Result<()> {
    let (mut engine, _) = setup().await;
    let s = engine.scope(-1001);
    let product = Product {
        id: "ai".into(),
        title: "人工智慧".into(),
        description: "一個月功能訂閱".into(),
        feature: "ai".into(),
        provider: Provider::Stars,
        currency: "XTR".into(),
        amount_minor: 50,
        duration_seconds: 30 * 86400,
        digital_service: true,
    };
    payments::put_product(&engine.db, &engine.tenant, &product).await?;
    let order = payments::create(&engine.db, &s, 42, "ai", "request", 1000).await?;
    let receipt = Receipt {
        provider: Provider::Stars,
        id: format!("payment-{}", engine.tenant),
        order_id: order.id.clone(),
        buyer: 42,
        currency: "XTR".into(),
        amount_minor: 50,
        paid_at: 1020,
        evidence: json!({}),
    };
    let (a, b) = tokio::join!(
        payments::apply_receipt(&engine.db, &engine.tenant, &receipt, 1021),
        payments::apply_receipt(&engine.db, &engine.tenant, &receipt, 1021)
    );
    assert_ne!(a?, b?);
    assert!(payments::active(&engine.db, &s, "ai", 1022).await?);
    engine.api = Arc::new(Api {
        fail_send: true,
        ..Default::default()
    });
    let job = engine.db.claim_job(&engine.tenant, 1022).await?.unwrap();
    execute_job(&engine, &job).await?;
    let state: String = sqlx::query_scalar(&engine.db.sql("SELECT state FROM jobs WHERE id=?"))
        .bind(&job.id)
        .fetch_one(&engine.db.pool)
        .await?;
    assert_eq!(state, "uncertain");
    assert!(!payments::apply_receipt(&engine.db, &engine.tenant, &receipt, 1100).await?);
    let expiry: i64 =
        sqlx::query_scalar(&engine.db.sql(
            "SELECT expires_at FROM entitlements WHERE tenant=? AND chat_id=? AND feature='ai'",
        ))
        .bind(&s.tenant)
        .bind(s.chat)
        .fetch_one(&engine.db.pool)
        .await?;
    assert_eq!(expiry, 1021 + 30 * 86400);
    Ok(())
}
#[tokio::test]
async fn wrong_or_late_payment_does_not_grant_entitlement() -> Result<()> {
    let (engine, _) = setup().await;
    let s = engine.scope(-1001);
    let product = Product {
        id: "card".into(),
        title: "名片".into(),
        description: "名片".into(),
        feature: "card".into(),
        provider: Provider::Stars,
        currency: "XTR".into(),
        amount_minor: 10,
        duration_seconds: 86400,
        digital_service: true,
    };
    payments::put_product(&engine.db, &engine.tenant, &product).await?;
    let order = payments::create(&engine.db, &s, 42, "card", "request", 1000).await?;
    let mut receipt = Receipt {
        provider: Provider::Stars,
        id: format!("receipt-{}", engine.tenant),
        order_id: order.id,
        buyer: 42,
        currency: "XTR".into(),
        amount_minor: 9,
        paid_at: 1020,
        evidence: json!({}),
    };
    assert!(
        payments::apply_receipt(&engine.db, &engine.tenant, &receipt, 1021)
            .await
            .is_err()
    );
    receipt.amount_minor = 10;
    receipt.paid_at = 1601;
    assert!(
        payments::apply_receipt(&engine.db, &engine.tenant, &receipt, 1602)
            .await
            .is_err()
    );
    assert!(!payments::active(&engine.db, &s, "card", 1602).await?);
    Ok(())
}
#[tokio::test]
async fn lottery_duplicate_entry_debits_once_and_cancel_refunds_once() -> Result<()> {
    let (engine, _) = setup().await;
    let s = engine.scope(-1001);
    points::adjust(&engine.db, &s, 42, 20, "seed", "admin").await?;
    let lottery = lottery::Lottery {
        kind: lottery::Kind::Points,
        cost: 7,
        ..Default::default()
    };
    lottery::create(&engine.db, &s, &lottery, 1000).await?;
    let data = json!({});
    let (a, b) = tokio::join!(
        lottery::join(&engine.db, &s, &lottery, 42, &data, 1001),
        lottery::join(&engine.db, &s, &lottery, 42, &data, 1001)
    );
    assert_ne!(a?.0, b?.0);
    assert_eq!(points::balance(&engine.db, &s, 42).await?, 13);
    assert!(lottery::cancel(&engine.db, &s, &lottery.id).await?);
    assert!(!lottery::cancel(&engine.db, &s, &lottery.id).await?);
    assert_eq!(points::balance(&engine.db, &s, 42).await?, 20);
    let body: String = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&engine.tenant)
    .bind(format!("lottery-cancel:{}", lottery.id))
    .fetch_one(&engine.db.pool)
    .await?;
    let notice: Value = serde_json::from_str(&body)?;
    assert_eq!(
        notice["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "lib:lot:-1001:0"
    );
    assert_eq!(
        notice["body"]["reply_markup"]["inline_keyboard"][1][0]["callback_data"],
        "home"
    );
    Ok(())
}
#[tokio::test]
async fn duplicate_draw_returns_persisted_winners_and_rejects_late_join() -> Result<()> {
    let (engine, _) = setup().await;
    let s = engine.scope(-1001);
    let lottery = lottery::Lottery::default();
    lottery::create(&engine.db, &s, &lottery, 1000).await?;
    for user in [42, 43, 44] {
        lottery::join(&engine.db, &s, &lottery, user, &json!({}), 1001).await?;
    }
    let (a, b) = tokio::join!(
        lottery::draw(&engine.db, &s, &lottery.id, 1002),
        lottery::draw(&engine.db, &s, &lottery.id, 1002)
    );
    assert_eq!(a?, b?);
    let body: String = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&engine.tenant)
    .bind(format!("lottery-result:{}", lottery.id))
    .fetch_one(&engine.db.pool)
    .await?;
    let result: Value = serde_json::from_str(&body)?;
    assert_eq!(
        result["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "lib:lot:-1001:0"
    );
    assert_eq!(
        result["body"]["reply_markup"]["inline_keyboard"][1][0]["callback_data"],
        "home"
    );
    assert!(
        lottery::join(&engine.db, &s, &lottery, 45, &json!({}), 1003)
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn queued_unban_cannot_run_if_ban_has_unknown_outcome() -> Result<()> {
    let (engine, _) = setup().await;
    let effects = vec![
        gouer::model::Effect::new("banChatMember", json!({"chat_id":-1001,"user_id":42})),
        gouer::model::Effect::new("unbanChatMember", json!({"chat_id":-1001,"user_id":42})),
    ];
    let mut tx = engine.db.pool.begin().await?;
    engine
        .db
        .enqueue_effects_tx(
            &mut tx,
            &format!("{}:kick", engine.tenant),
            &engine.tenant,
            &effects,
            10,
        )
        .await?;
    tx.commit().await?;
    let first = engine.db.claim_job(&engine.tenant, 10).await?.unwrap();
    engine
        .db
        .finish_job(&first.id, "uncertain", "network outcome unknown", 10)
        .await?;
    assert!(engine.db.claim_job(&engine.tenant, 11).await?.is_none());
    Ok(())
}
#[tokio::test]
async fn permissions_are_recorded_only_after_platform_success() -> Result<()> {
    let (engine, api) = setup().await;
    let s = engine.scope(-1001);
    // The administrator 1 manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&engine.db, &engine.tenant, 1, 1, 10).await?;
    gouer::content::group::manual(&engine, &s, 1, 1, true, 10).await?;
    assert_ne!(
        engine.db.settings::<Value>(&s, "group_state").await?["closed"],
        true
    );
    let job = engine.db.claim_job(&engine.tenant, 10).await?.unwrap();
    execute_job(&engine, &job).await?;
    assert_eq!(
        engine.db.settings::<Value>(&s, "group_state").await?["closed"],
        true
    );
    gouer::content::group::manual(&engine, &s, 1, 2, false, 11).await?;
    let job = engine.db.claim_job(&engine.tenant, 11).await?.unwrap();
    execute_job(&engine, &job).await?;
    let calls = api.calls.lock().unwrap();
    let reopen = calls
        .iter()
        .rev()
        .find(|(method, _)| method == "setChatPermissions")
        .unwrap();
    assert_eq!(reopen.1["permissions"]["can_send_photos"], false);
    Ok(())
}
#[test]
fn currency_conversion_is_integer_exact() {
    assert_eq!(payments::decimal_units("0.000001", 6).unwrap(), 1);
    assert_eq!(payments::decimal_units("10.01", 6).unwrap(), 10_010_000);
    for value in ["1e6", "NaN", "-1", "0.0000001", "1.2.3"] {
        assert!(payments::decimal_units(value, 6).is_err());
    }
}
