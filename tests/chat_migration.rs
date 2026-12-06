use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::{
        delivery::{self, AfterSend},
        library, migration, welcome,
    },
    db::Database,
    engagement::{lottery, points},
    model::{Effect, Update, User},
    moderation::{auth, reaction},
    payments,
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

const OLD: i64 = -4123;
const NEW: i64 = -1009876543210;
const AT: i64 = 1_800_000_000;
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    deny: AtomicBool,
    pause: AtomicBool,
    began: Notify,
    release: Notify,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> std::result::Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        if method == "sendMessage" && self.pause.swap(false, Ordering::SeqCst) {
            self.began.notify_one();
            self.release.notified().await;
        }
        Ok(match method {
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"Upgraded","permissions":{"can_send_messages":true}})
            }
            "getChatMember" => {
                json!({"status":if self.deny.load(Ordering::SeqCst){"member"}else{"administrator"},"can_manage_chat":true,"can_delete_messages":true,"can_restrict_members":true})
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":42}}]),
            "sendMessage" | "sendPhoto" => {
                json!({"message_id":700,"date":AT,"chat":{"id":body["chat_id"]}})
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
    ) -> std::result::Result<Value, ApiError> {
        self.call(method, body).await
    }
}
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "42") });
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    setup_db(db).await
}
async fn setup_db(db: Database) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let engine = Engine {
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
    sqlx::query(&engine.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'group','Original',42)",
    ))
    .bind(&engine.tenant)
    .bind(OLD)
    .execute(&engine.db.pool)
    .await?;
    Ok((engine, api))
}
fn event(id: i64, from: bool) -> Update {
    let body = if from {
        json!({"message_id":1,"date":AT,"chat":{"id":NEW,"type":"supergroup"},"migrate_from_chat_id":OLD})
    } else {
        json!({"message_id":2,"date":AT,"chat":{"id":OLD,"type":"group"},"migrate_to_chat_id":NEW})
    };
    serde_json::from_value(json!({"update_id":id,"message":body})).unwrap()
}
fn callback(data: &str) -> Update {
    serde_json::from_value(json!({"update_id":900,"callback_query":{"id":"private-old-button","from":{"id":42,"first_name":"Admin"},"message":{"message_id":50,"date":AT,"chat":{"id":42,"type":"private"}},"data":data}})).unwrap()
}
async fn state(engine: &Engine) -> Result<(String, String)> {
    Ok(sqlx::query_as(
        &engine
            .db
            .sql("SELECT state,reason FROM chat_migrations WHERE tenant=? AND old_chat=?"),
    )
    .bind(&engine.tenant)
    .bind(OLD)
    .fetch_one(&engine.db.pool)
    .await?)
}
async fn count(engine: &Engine, table: &str, chat: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(&engine.db.sql(&format!(
        "SELECT COUNT(*) FROM {table} WHERE tenant=? AND chat_id=?"
    )))
    .bind(&engine.tenant)
    .bind(chat)
    .fetch_one(&engine.db.pool)
    .await?)
}

#[tokio::test]
async fn upgrade_carries_settings_ledger_sessions_lottery_and_entitlements_atomically() -> Result<()>
{
    let (e, _) = setup().await?;
    let old = e.scope(OLD);
    let new = e.scope(NEW);
    auth::save_visit_decision(&e.db, &old, 42, "preserved-visit", false, "challenge", AT).await?;
    let configured = json!({"required_channels":[OLD,-50],"text":OLD.to_string(),"user_id":42});
    e.db.put_settings(&old, "qualifier", &configured).await?;
    e.db.put_settings(&e.scope(-500), "qualifier", &configured)
        .await?;
    let points_settings = points::Settings::default();
    let first = points::checkin(&e.db, &old, 42, AT, &points_settings).await?;
    settings::save_session(
        &e.db,
        &e.tenant,
        42,
        &settings::Session {
            origin: None,
            chat: OLD,
            module: "night".into(),
            field: "enabled".into(),
            sub: None,
        },
        AT,
    )
    .await?;
    settings::save_session(
        &e.db,
        &e.tenant,
        43,
        &settings::Session {
            chat: OLD,
            module: "words".into(),
            field: "words".into(),
            origin: Some(settings::MenuOrigin {
                chat: OLD,
                message: 11,
            }),
            sub: None,
        },
        AT,
    )
    .await?;
    let lot = lottery::Lottery {
        closes_at: AT + 3600,
        prizes: vec!["Prize".into()],
        required_chats: vec![OLD],
        report_chat: OLD,
        ..Default::default()
    };
    lottery::create(&e.db, &old, &lot, AT).await?;
    let product = payments::Product {
        id: "access".into(),
        title: "Access".into(),
        description: "test".into(),
        feature: "ai".into(),
        provider: payments::Provider::Stars,
        currency: "XTR".into(),
        amount_minor: 10,
        duration_seconds: 3600,
        digital_service: true,
    };
    payments::put_product(&e.db, &e.tenant, &product).await?;
    let order = payments::create(&e.db, &old, 42, &product.id, "order", AT).await?;
    let draft = library::create(&e.db, &old, "kw", 42, "same-draft", AT).await?;
    let receipt = payments::Receipt {
        provider: payments::Provider::Stars,
        id: uuid::Uuid::new_v4().to_string(),
        order_id: order.id.clone(),
        buyer: 42,
        currency: "XTR".into(),
        amount_minor: 10,
        paid_at: AT,
        evidence: json!({"chat":OLD}),
    };
    assert!(payments::apply_receipt(&e.db, &e.tenant, &receipt, AT).await?);
    e.handle(&event(100, false), AT + 1).await?;
    assert_eq!(
        auth::visit_decision(&e.db, &new, 42, "preserved-visit").await?,
        Some(false)
    );
    assert_eq!(
        auth::visit_decision(&e.db, &old, 42, "preserved-visit").await?,
        None
    );
    assert_eq!(state(&e).await?.0, "applied");
    assert_eq!(migration::resolve(&e.db, &e.tenant, OLD).await?, NEW);
    assert_eq!(points::balance(&e.db, &new, 42).await?, first.total);
    assert!(
        !points::checkin(&e.db, &new, 42, AT + 2, &points_settings)
            .await?
            .added
    );
    assert_eq!(count(&e, "points", OLD).await?, 0);
    let value: Value = e.db.settings(&new, "qualifier").await?;
    assert_eq!(value["required_channels"], json!([NEW, -50]));
    assert_eq!(value["text"], OLD.to_string());
    assert_eq!(
        e.db.settings::<Value>(&e.scope(-500), "qualifier").await?["required_channels"],
        json!([NEW, -50])
    );
    assert_eq!(
        settings::session(&e.db, &e.tenant, 42, AT + 2)
            .await?
            .unwrap()
            .chat,
        NEW
    );
    assert!(
        settings::session(&e.db, &e.tenant, 43, AT + 2)
            .await?
            .is_none()
    );
    let retained: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM sessions WHERE tenant=? AND user_id=43"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let retained: Value = serde_json::from_str(&retained)?;
    assert_eq!(retained["origin"]["chat"], OLD);
    assert_eq!(retained["origin"]["message"], 11);

    let (scope, moved, _) = lottery::get(&e.db, &e.tenant, &lot.id).await?;
    assert_eq!(scope.chat, NEW);
    assert_eq!(moved.required_chats, vec![NEW]);
    assert_eq!(moved.report_chat, NEW);
    assert_eq!(
        payments::get(&e.db, &e.tenant, &order.id)
            .await?
            .0
            .scope
            .chat,
        NEW
    );
    assert!(payments::active(&e.db, &new, "ai", AT + 2).await?);
    assert!(!payments::apply_receipt(&e.db, &e.tenant, &receipt, AT + 2).await?);
    assert_eq!(
        payments::create(&e.db, &new, 42, &product.id, "order", AT + 2)
            .await?
            .id,
        order.id
    );
    assert_eq!(
        library::create(&e.db, &new, "kw", 42, "same-draft", AT + 2)
            .await?
            .id,
        draft.id
    );
    let evidence:String=sqlx::query_scalar(&e.db.sql("SELECT body FROM chat_migration_snapshots WHERE tenant=? AND old_chat=? AND category='point_entries'"))
        .bind(&e.tenant).bind(OLD).fetch_one(&e.db.pool).await?;
    assert_eq!(serde_json::from_str::<Value>(&evidence)?[0]["chat_id"], OLD);
    assert_eq!(count(&e, "grants", NEW).await?, 1);
    Ok(())
}

#[tokio::test]
async fn upgrade_carries_card_titles_and_art() -> Result<()> {
    // 09-28: titles and artwork belong to each group, so they move with it;
    // while 群名片 is paused (09-29) its data is kept, and still moves.
    let (e, _) = setup().await?;
    let (old, new) = (e.scope(OLD), e.scope(NEW));
    e.db.put_settings(
        &old,
        "card",
        &json!({"enabled":true,"style_vip":"gold_ring"}),
    )
    .await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO card_titles (tenant,chat_id,user_id,title,set_by,updated_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(OLD)
    .bind(42_i64)
    .bind("店长")
    .bind(42_i64)
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO card_group_assets (tenant,chat_id,style,kind,body,updated_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(OLD)
    .bind("black_gold")
    .bind("background")
    .bind("aW1hZ2U=")
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    e.handle(&event(100, false), AT + 1).await?;
    assert_eq!(state(&e).await?.0, "applied");
    let title: Option<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT title FROM card_titles WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(NEW)
    .bind(42_i64)
    .fetch_optional(&e.db.pool)
    .await?;
    assert_eq!(title.as_deref(), Some("店长"));
    let art: Option<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM card_group_assets WHERE tenant=? AND chat_id=? AND style='black_gold' AND kind='background'",
    ))
    .bind(&e.tenant)
    .bind(NEW)
    .fetch_optional(&e.db.pool)
    .await?;
    assert_eq!(art.as_deref(), Some("aW1hZ2U="));
    assert_eq!(count(&e, "card_titles", OLD).await?, 0);
    assert_eq!(count(&e, "card_group_assets", OLD).await?, 0);
    let card: Value = e.db.settings(&new, "card").await?;
    assert_eq!(card["style_vip"], "gold_ring");
    // The move is on record, and an old button reaches the new group.
    let evidence: String = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM chat_migration_snapshots WHERE tenant=? AND old_chat=? AND category='card_titles'",
    ))
    .bind(&e.tenant)
    .bind(OLD)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&evidence)?[0]["title"],
        "店长"
    );
    for (button, moved) in [
        (format!("cardn:{OLD}:0"), format!("cardn:{NEW}:0")),
        (format!("cardp:{OLD}:v"), format!("cardp:{NEW}:v")),
        (format!("carda:{OLD}:glass"), format!("carda:{NEW}:glass")),
        (format!("cardu:{OLD}"), format!("cardu:{NEW}")),
    ] {
        assert_eq!(
            migration::normalize_callback(&e.db, &e.tenant, &button).await?,
            moved
        );
    }
    Ok(())
}

#[tokio::test]
async fn both_service_events_and_replays_do_not_overwrite_new_settings_or_repeat_notice()
-> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(&e.scope(OLD), "welcome", &json!({"enabled":true}))
        .await?;
    let first = event(100, true);
    e.db.receive(&e.tenant, &first).await?;
    e.process(&first, AT).await?;
    e.db.put_settings(
        &e.scope(NEW),
        "welcome",
        &json!({"enabled":false,"changed":"after migration"}),
    )
    .await?;
    let to = event(101, false);
    let from = event(102, true);
    let (a, b) = tokio::join!(e.handle(&to, AT + 1), e.handle(&from, AT + 1));
    a?;
    b?;
    assert_eq!(
        e.db.settings::<Value>(&e.scope(NEW), "welcome").await?["changed"],
        "after migration"
    );
    let notices: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:migration:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(notices, 1);
    // The administrator 42 manages the new group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, 42, 42, AT).await?;
    let replies = e
        .handle(&callback(&format!("m:{OLD}:welcome")), AT + 2)
        .await?;
    // The page renders for the migrated chat: its controls carry the new id.
    assert!(replies.iter().any(|r| {
        r.body["reply_markup"]
            .to_string()
            .contains(&format!(":{NEW}:"))
    }));
    Ok(())
}

#[tokio::test]
async fn conflicting_destination_keeps_both_sides_and_holds_later_events() -> Result<()> {
    let (e, api) = setup().await?;
    points::adjust(&e.db, &e.scope(OLD), 42, 10, "old", "admin").await?;
    points::adjust(&e.db, &e.scope(NEW), 42, 20, "new", "admin").await?;
    e.handle(&event(100, false), AT).await?;
    assert_eq!(state(&e).await?.0, "review");
    assert_eq!(points::balance(&e.db, &e.scope(OLD), 42).await?, 10);
    assert_eq!(points::balance(&e.db, &e.scope(NEW), 42).await?, 20);
    let message: Update = serde_json::from_value(
        json!({"update_id":200,"message":{"message_id":1,"date":AT,"chat":{"id":NEW,"type":"supergroup"},"from":{"id":42},"text":"/bind"}}),
    )?;
    e.db.receive(&e.tenant, &message).await?;
    e.process(&message, AT + 1).await?;
    let inbox: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM inbox WHERE tenant=? AND update_id=200"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(inbox, "quarantined");
    assert!(
        e.handle(&callback(&format!("v:{OLD}:42:nonce:0")), AT + 1)
            .await
            .is_err()
    );
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(method, _)| method.starts_with("get"))
    );
    Ok(())
}

#[tokio::test]
async fn uncertain_work_and_missing_rights_preserve_old_state_without_resending() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(OLD), "sample", &json!({"old":true}))
        .await?;
    let id = format!("{}:uncertain", e.tenant);
    e.db.enqueue(
        &id,
        &e.scope(OLD),
        "telegram",
        &serde_json::to_value(Effect::message(OLD, "unknown"))?,
        AT,
    )
    .await?;
    e.db.finish_job(&id, "uncertain", "unknown", AT).await?;
    e.handle(&event(100, false), AT).await?;
    assert!(state(&e).await?.1.contains("uncertain"));
    assert!(
        e.db.settings::<Value>(&e.scope(NEW), "sample")
            .await?
            .is_null()
    );
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|(m, _)| m.starts_with("get"))
    );
    let (e, api) = setup().await?;
    api.deny.store(true, Ordering::SeqCst);
    e.handle(&event(100, false), AT).await?;
    assert!(state(&e).await?.1.contains("administrator"));
    assert_eq!(count(&e, "chats", NEW).await?, 0);
    Ok(())
}

#[tokio::test]
async fn scoped_deployment_does_not_implicitly_allow_the_new_group() -> Result<()> {
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([OLD], [42])?;
    e.handle(&event(100, false), AT).await?;
    assert!(state(&e).await?.1.contains("deployment scope"));
    assert!(api.calls.lock().unwrap().is_empty());
    e.access = Access::restricted([OLD, NEW], [42])?;
    migration::retry(&e, OLD, AT + 1).await?;
    assert!(migration::retry(&e, -999, AT + 1).await.is_err());
    assert_eq!(state(&e).await?.0, "applied");
    Ok(())
}

#[tokio::test]
async fn public_message_ids_remain_old_while_private_verification_can_finish() -> Result<()> {
    let (e, _) = setup().await?;
    let user = User {
        id: 42,
        first_name: "Member".into(),
        ..Default::default()
    };
    welcome::observe(&e.db, &e.scope(OLD), &user, "Original", AT, 10, false).await?;
    auth::start(
        &e.db,
        &e.scope(OLD),
        &user,
        42,
        true,
        &auth::Settings::default(),
        json!({"can_send_messages":true}),
        AT,
    )
    .await?;
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=42"),
    )
    .bind(&e.tenant)
    .bind(OLD)
    .fetch_one(&e.db.pool)
    .await?;
    let challenge: auth::Challenge = serde_json::from_str(&body)?;
    let slot = format!("verify:{OLD}:{}", challenge.nonce);
    // The question shown in the private chat (09-28 私聊作答) moves too.
    let question = format!("verify-dm:{OLD}:{}", challenge.nonce);
    for (chat, slot, message) in [
        (42, slot.clone(), 20),
        (42, question, 21),
        (OLD, "welcome".into(), 1),
    ] {
        sqlx::query(&e.db.sql(
            "INSERT INTO message_slots (tenant,chat_id,slot,message_id,sent_at) VALUES (?,?,?,?,?)",
        ))
        .bind(&e.tenant)
        .bind(chat)
        .bind(slot)
        .bind(message)
        .bind(AT)
        .execute(&e.db.pool)
        .await?;
    }
    e.db.enqueue(
        &format!("{}:delete", e.tenant),
        &e.scope(OLD),
        "telegram",
        &serde_json::to_value(Effect::delete(OLD, 1))?,
        AT,
    )
    .await?;
    sqlx::query(&e.db.sql("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at,accepted) VALUES (?,?,42,1,?,1)"))
        .bind(&e.tenant).bind(OLD).bind(AT).execute(&e.db.pool).await?;
    e.handle(&event(100, false), AT + 1).await?;
    assert_eq!(count(&e, "message_slots", OLD).await?, 1);
    assert_eq!(count(&e, "message_slots", NEW).await?, 0);
    let state: String = sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
        .bind(format!("{}:delete", e.tenant))
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(state, "quarantined");
    let moved_slots: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT slot FROM message_slots WHERE tenant=? AND chat_id=42 ORDER BY message_id",
        ))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    assert_eq!(
        moved_slots,
        [
            format!("verify:{NEW}:{}", challenge.nonce),
            format!("verify-dm:{NEW}:{}", challenge.nonce)
        ]
    );
    let response = e
        .handle(
            &callback(&format!(
                "v:{OLD}:42:{}:{}",
                challenge.nonce, challenge.correct
            )),
            AT + 2,
        )
        .await?;
    assert_eq!(response[0].body["text"], "驗證成功。");
    assert_eq!(count(&e, "verifications", OLD).await?, 0);
    sqlx::query(&e.db.sql("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at,accepted) VALUES (?,?,42,1,?,1)"))
        .bind(&e.tenant).bind(NEW).bind(AT+1).execute(&e.db.pool).await?;
    assert_eq!(e.db.message_count(&e.scope(NEW), 42, true, None).await?, 2);
    Ok(())
}

#[tokio::test]
async fn queued_announcement_keeps_its_cursor_and_updated_revision_guard() -> Result<()> {
    let (e, api) = setup().await?;
    let record = library::create(&e.db, &e.scope(OLD), "ann", 42, "ann", AT).await?;
    let mut body = record.body.clone();
    body["content"] = json!({"text":"Scheduled once"});
    body["schedule"] = json!({"kind":"once","at":AT+1});
    library::save(&e.db, &record, body, "active", 42, AT).await?;
    schedule_once(&e, AT + 2).await?;
    e.handle(&event(100, false), AT + 3).await?;
    let migrated = library::get(&e.db, &e.tenant, &record.id).await?;
    let row: (String, i64, String) = sqlx::query_as(
        &e.db
            .sql("SELECT id,chat_id,body FROM jobs WHERE tenant=? AND id LIKE 'lib:%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(row.1, NEW);
    assert_eq!(
        serde_json::from_str::<Value>(&row.2)?["body"]["_content_revision"]["revision"],
        migrated.revision
    );
    while let Some(job) = e.db.claim_job(&e.tenant, AT + 4).await? {
        execute_job_at(&e, &job, AT + 4).await?;
    }
    assert_eq!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == "sendMessage"
                && b["text"] == "Scheduled once"
                && b["chat_id"] == NEW)
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn migration_waits_for_inflight_receipt_then_quarantines_old_cleanup() -> Result<()> {
    let (e, api) = setup().await?;
    let mut send = Effect::message(OLD, "in flight");
    AfterSend {
        welcome: true,
        delete_after: 60,
        ..Default::default()
    }
    .attach(&mut send)?;
    e.db.enqueue(
        &format!("{}:send", e.tenant),
        &e.scope(OLD),
        "telegram",
        &serde_json::to_value(send)?,
        AT,
    )
    .await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    api.pause.store(true, Ordering::SeqCst);
    let running = e.clone();
    let send = tokio::spawn(async move { execute_job_at(&running, &job, AT).await });
    api.began.notified().await;
    let upgrading = e.clone();
    let change = tokio::spawn(async move { upgrading.handle(&event(100, false), AT + 1).await });
    tokio::task::yield_now().await;
    assert!(!change.is_finished());
    api.release.notify_one();
    send.await??;
    change.await??;
    assert_eq!(state(&e).await?.0, "applied");
    assert_eq!(count(&e, "message_slots", OLD).await?, 1);
    let deletion: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM jobs WHERE tenant=? AND body LIKE '%deleteMessages%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(deletion, "quarantined");
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m.starts_with("delete"))
    );
    Ok(())
}

#[tokio::test]
async fn active_reaction_evidence_survives_upgrade_without_reusing_question_message_id()
-> Result<()> {
    let (e, _) = setup().await?;
    let test = reaction::start(&e.db, &e.scope(OLD), 42, "zh-TW", "test", AT).await?;
    let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    delivery::received(&e.db, &job, &json!({"message_id":5}), AT).await?;
    delivery::finish(&e.db, &e.tenant, &job.id, AT).await?;
    let user = User {
        id: 42,
        first_name: "Member".into(),
        ..Default::default()
    };
    reaction::answer(
        &e.db,
        &e.tenant,
        &test.id,
        &user,
        OLD,
        5,
        0,
        25,
        AT * 1000 + 1500,
        AT + 2,
    )
    .await?;
    e.handle(&event(100, false), AT + 3).await?;
    let migrated = reaction::get(&e.db, &e.tenant, &test.id).await?;
    assert_eq!(
        (
            migrated.scope.chat,
            migrated.message,
            migrated.state.as_str()
        ),
        (NEW, 0, "closed")
    );
    assert_eq!(reaction::answers(&e.db, &migrated).await?.len(), 1);
    assert_eq!(
        reaction::start(&e.db, &e.scope(NEW), 42, "zh-TW", "test", AT + 4)
            .await?
            .id,
        test.id
    );
    assert!(
        reaction::start(&e.db, &e.scope(NEW), 42, "zh-TW", "new", AT + 4)
            .await
            .is_ok()
    );
    Ok(())
}

#[tokio::test]
async fn applied_upgrade_and_snapshot_survive_reopen_and_ignore_late_old_messages() -> Result<()> {
    bot_owner();
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite:///private/tmp/gouer-migration-{}.sqlite?mode=rwc",
            uuid::Uuid::new_v4()
        )
    });
    let (db, api) = setup_db(Database::connect(&url).await?).await?;
    db.db
        .put_settings(&db.scope(OLD), "sample", &json!({"keep":true}))
        .await?;
    db.handle(&event(100, false), AT).await?;
    db.db.pool.close().await;
    let e = Engine {
        db: Database::connect(&url).await?,
        ..db
    };
    assert_eq!(migration::resolve(&e.db, &e.tenant, OLD).await?, NEW);
    let old: Update = serde_json::from_value(
        json!({"update_id":200,"message":{"message_id":15,"date":AT,"chat":{"id":OLD,"type":"group"},"from":{"id":42},"text":"/bind"}}),
    )?;
    api.calls.lock().unwrap().clear();
    e.db.receive(&e.tenant, &old).await?;
    e.process(&old, AT + 1).await?;
    assert!(api.calls.lock().unwrap().is_empty());
    assert_eq!(
        e.db.settings::<Value>(&e.scope(NEW), "sample").await?["keep"],
        true
    );
    let snapshots: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM chat_migration_snapshots WHERE tenant=? AND old_chat=?"),
    )
    .bind(&e.tenant)
    .bind(OLD)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(snapshots > 0);
    e.db.pool.close().await;
    Ok(())
}

#[tokio::test]
async fn blocked_groups_do_not_starve_other_announcements_or_claims_and_private_jobs_wait()
-> Result<()> {
    let (e, _) = setup().await?;
    points::adjust(&e.db, &e.scope(NEW), 42, 1, "conflict", "admin").await?;
    e.handle(&event(100, false), AT).await?;
    for i in 0..101 {
        let chat = if i < 100 { OLD } else { -9999 };
        let draft =
            library::create(&e.db, &e.scope(chat), "ann", 42, &format!("ann{i}"), AT).await?;
        let mut body = draft.body.clone();
        body["content"] = json!({"text":"Pending"});
        body["schedule"] = json!({"kind":"once","at":AT+1});
        library::save(&e.db, &draft, body, "active", 42, AT).await?;
    }
    for i in 0..60 {
        let effect = Effect::new(
            "sendMessage",
            json!({"chat_id":42,"text":"Private challenge","_verification":{"chat":OLD,"user":42,"nonce":"held","state":"pending"}}),
        );
        e.db.enqueue(
            &format!("{}:held:{i:03}", e.tenant),
            &e.scope(42),
            "telegram",
            &serde_json::to_value(effect)?,
            AT,
        )
        .await?;
    }
    schedule_once(&e, AT + 2).await?;
    let job = e.db.claim_job(&e.tenant, AT + 2).await?.unwrap();
    assert_eq!(job.chat, -9999);
    let untouched:i64=sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND chat_id=42 AND state='pending' AND attempts=0"))
        .bind(&e.tenant).fetch_one(&e.db.pool).await?;
    assert_eq!(untouched, 60);
    let untouched:i64=sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM content_library WHERE tenant=? AND chat_id=? AND last_run_at=0 AND next_due_at>0"))
        .bind(&e.tenant).bind(OLD).fetch_one(&e.db.pool).await?;
    assert_eq!(untouched, 100);
    Ok(())
}

#[tokio::test]
async fn unsupported_ledger_identity_rolls_back_all_moved_rows_and_snapshots() -> Result<()> {
    let (e, _) = setup().await?;
    points::adjust(&e.db, &e.scope(OLD), 42, 10, "seed", "admin").await?;
    e.db.put_settings(&e.scope(OLD), "sample", &json!({"original":true}))
        .await?;
    sqlx::query(&e.db.sql("INSERT INTO point_entries (id,tenant,chat_id,user_id,delta,reason,created_at) VALUES (?,?,?,42,0,'legacy',?)"))
        .bind(uuid::Uuid::new_v4().to_string()).bind(&e.tenant).bind(OLD).bind(AT).execute(&e.db.pool).await?;
    assert!(e.handle(&event(100, false), AT).await.is_err());
    assert_eq!(state(&e).await?.0, "review");
    assert_eq!(points::balance(&e.db, &e.scope(OLD), 42).await?, 10);
    assert_eq!(count(&e, "points", NEW).await?, 0);
    assert!(
        e.db.settings::<Value>(&e.scope(NEW), "sample")
            .await?
            .is_null()
    );
    let snapshots: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM chat_migration_snapshots WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(snapshots, 0);
    Ok(())
}

#[tokio::test]
async fn closed_permission_mismatch_preserves_baseline_but_empty_destination_registration_is_valid()
-> Result<()> {
    let (e, _) = setup().await?;
    let settings = gouer::content::group::State {
        closed: true,
        manual_closed: true,
        previous: json!({"can_send_messages":true}),
        applied: json!({"can_send_messages":false}),
        ..Default::default()
    };
    e.db.put_settings(&e.scope(OLD), "group_state", &settings)
        .await?;
    e.handle(&event(100, false), AT).await?;
    assert!(state(&e).await?.1.contains("permissions"));
    assert_eq!(
        e.db.settings::<gouer::content::group::State>(&e.scope(OLD), "group_state")
            .await?
            .previous,
        settings.previous
    );
    let (e, _) = setup().await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'supergroup','New',42)",
    ))
    .bind(&e.tenant)
    .bind(NEW)
    .execute(&e.db.pool)
    .await?;
    gouer::content::group::reconcile(&e, &e.scope(NEW), AT).await?;
    e.db.put_settings(&e.scope(OLD), "sample", &json!({"original":true}))
        .await?;
    e.handle(&event(100, true), AT + 1).await?;
    assert_eq!(state(&e).await?.0, "applied");
    assert_eq!(
        e.db.settings::<Value>(&e.scope(NEW), "sample").await?["original"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn payment_during_migration_review_is_declined_or_saved_for_manual_reconciliation()
-> Result<()> {
    let (e, _) = setup().await?;
    let product = payments::Product {
        id: "access".into(),
        title: "Access".into(),
        description: "test".into(),
        feature: "ai".into(),
        provider: payments::Provider::Stars,
        currency: "XTR".into(),
        amount_minor: 10,
        duration_seconds: 3600,
        digital_service: true,
    };
    payments::put_product(&e.db, &e.tenant, &product).await?;
    let order = payments::create(&e.db, &e.scope(OLD), 42, &product.id, "order", AT).await?;
    points::adjust(&e.db, &e.scope(NEW), 42, 1, "conflict", "admin").await?;
    e.handle(&event(100, false), AT).await?;
    let checkout: Update = serde_json::from_value(
        json!({"update_id":200,"pre_checkout_query":{"id":"checkout","from":{"id":42},"invoice_payload":order.id,"currency":"XTR","total_amount":10}}),
    )?;
    let effects = e.handle(&checkout, AT + 1).await?;
    assert_eq!(effects[0].body["ok"], false);
    let paid: Update = serde_json::from_value(
        json!({"update_id":201,"message":{"message_id":2,"date":AT+1,"chat":{"id":42,"type":"private"},"from":{"id":42},"successful_payment":{"telegram_payment_charge_id":uuid::Uuid::new_v4().to_string(),"invoice_payload":order.id,"currency":"XTR","total_amount":10}}}),
    )?;
    let response = e.handle(&paid, AT + 2).await?;
    assert!(
        response[0].body["text"]
            .as_str()
            .unwrap()
            .contains("人工核對")
    );
    assert!(!payments::active(&e.db, &e.scope(OLD), "ai", AT + 2).await?);
    let audits: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='payment_review'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audits, 1);
    Ok(())
}
