use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    content::{
        delivery,
        group::{self, State},
        message::{Content, Keyword, Toggle},
        schedule::Night,
    },
    db::Database,
    engagement::points,
    model::{Effect, Update},
    runtime::{execute_job_at, schedule_once},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Notify;
const CHAT: i64 = -1001;
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: someone who is
/// in none of the groups here (人群權限分組, 10-10). The administrator who
/// runs the tests is on the bot's 授權名單, so what they may do rests on the
/// platform's record of them (第四組), as these tests take it away.
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "900") });
}
fn night_at() -> i64 {
    chrono::DateTime::parse_from_rfc3339("2026-09-23T15:00:00Z")
        .unwrap()
        .timestamp()
}
fn baseline() -> Value {
    json!({"can_send_messages":true,"can_send_audios":true,"can_send_documents":true,"can_send_photos":false,"can_send_videos":true,"can_send_video_notes":false,"can_send_voice_notes":true,"can_send_polls":true,"can_send_other_messages":true,"can_add_web_page_previews":false,"can_change_info":false,"can_invite_users":true,"can_pin_messages":false,"can_react_to_messages":true,"can_edit_tag":false,"can_manage_topics":false})
}
#[derive(Clone, Copy)]
enum Failure {
    Unknown,
    Rejected,
    Rate,
    False,
}
#[derive(Default)]
struct Api {
    permissions: Mutex<HashMap<i64, Value>>,
    members: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<(String, Value)>>,
    failure: Mutex<Option<(String, Failure)>>,
    pause: AtomicBool,
    entered: Notify,
    resume: Notify,
}
impl Api {
    fn calls(&self, name: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == name)
            .map(|(_, v)| v.clone())
            .collect()
    }
    fn permissions(&self) -> Value {
        self.permissions
            .lock()
            .unwrap()
            .get(&CHAT)
            .cloned()
            .unwrap_or_else(baseline)
    }
    fn fail(&self, method: &str, failure: Failure) {
        *self.failure.lock().unwrap() = Some((method.into(), failure));
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> std::result::Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let failure = {
            let mut saved = self.failure.lock().unwrap();
            if saved.as_ref().is_some_and(|(m, _)| m == method) {
                saved.take().map(|(_, f)| f)
            } else {
                None
            }
        };
        if matches!(failure, Some(Failure::Rejected)) {
            return Err(ApiError::Rejected {
                code: 403,
                retry_after: None,
            });
        }
        if matches!(failure, Some(Failure::Rate)) {
            return Err(ApiError::Rejected {
                code: 429,
                retry_after: Some(1),
            });
        }
        if matches!(failure, Some(Failure::False)) {
            return Ok(json!(false));
        }
        match method {
            "getChatMember" => {
                if failure.is_some() {
                    return Err(ApiError::Transport);
                }
                let id = body["user_id"].as_i64().unwrap();
                Ok(self.members.lock().unwrap().get(&id).cloned().unwrap_or_else(||if matches!(id,1|99) { json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true}) } else { json!({"status":"member"}) }))
            }
            "getChat" => {
                if failure.is_some() {
                    return Err(ApiError::Transport);
                }
                let chat = body["chat_id"].as_i64().unwrap();
                Ok(
                    json!({"id":chat,"type":"supergroup","title":"群組","permissions":self.permissions.lock().unwrap().get(&chat).cloned().unwrap_or_else(baseline)}),
                )
            }
            "setChatPermissions" => {
                if self.pause.swap(false, Ordering::SeqCst) {
                    self.entered.notify_one();
                    self.resume.notified().await;
                }
                self.permissions.lock().unwrap().insert(
                    body["chat_id"].as_i64().unwrap(),
                    body["permissions"].clone(),
                );
                if failure.is_some() {
                    Err(ApiError::Transport)
                } else {
                    Ok(json!(true))
                }
            }
            _ => Ok(json!({"message_id":800,"date":night_at()})),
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
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'supergroup','test',1)",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    // The administrator 1 manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, 1, 1, 0).await?;
    Ok((e, api))
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    setup_url(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
        .await
}
async fn state(e: &Engine) -> Result<State> {
    e.db.settings(&e.scope(CHAT), "group_state").await
}
async fn night(e: &Engine, enabled: bool, notify: bool) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "night",
        &Night {
            enabled,
            notify,
            ..Default::default()
        },
    )
    .await
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..50 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("job loop did not settle")
}
async fn tick(e: &Engine, at: i64) -> Result<()> {
    schedule_once(e, at).await?;
    pump(e, at).await
}
async fn manual(e: &Engine, id: i64, closed: bool, at: i64) -> Result<()> {
    group::manual(e, &e.scope(CHAT), 1, id, closed, at).await
}
async fn queue(e: &Engine, effects: &[Effect], at: i64) -> Result<()> {
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &uuid::Uuid::new_v4().to_string(),
        &e.tenant,
        effects,
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[tokio::test]
async fn missed_end_time_restores_only_original_speech_permissions_even_without_notifications()
-> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    tick(&e, at).await?;
    assert!(state(&e).await?.closed);
    let mut current = api.permissions();
    assert_eq!(current["can_send_messages"], false);
    assert_eq!(current["can_invite_users"], true);
    assert_eq!(current["can_react_to_messages"], true);
    current["can_invite_users"] = json!(false);
    current["can_pin_messages"] = json!(true);
    api.permissions.lock().unwrap().insert(CHAT, current);
    tick(&e, at + 9 * 3600).await?;
    assert!(!state(&e).await?.closed);
    let restored = api.permissions();
    assert_eq!(restored["can_send_messages"], true);
    assert_eq!(restored["can_send_photos"], false);
    assert_eq!(restored["can_send_documents"], true);
    assert_eq!(restored["can_invite_users"], false);
    assert_eq!(restored["can_pin_messages"], true);
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}
#[tokio::test]
async fn disabling_night_or_making_empty_period_reopens_an_applied_restriction() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    tick(&e, at).await?;
    night(&e, false, false).await?;
    tick(&e, at + 60).await?;
    assert!(!state(&e).await?.closed);
    night(&e, true, false).await?;
    tick(&e, at + 120).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "night",
        &Night {
            enabled: true,
            notify: false,
            start_hour: 23,
            end_hour: 23,
            ..Default::default()
        },
    )
    .await?;
    tick(&e, at + 180).await?;
    assert!(!state(&e).await?.closed);
    assert_eq!(api.permissions(), baseline());
    Ok(())
}
#[tokio::test]
async fn rapid_manual_changes_cancel_pending_work_and_replays_do_not_replace_newer_intent()
-> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    manual(&e, 1, true, at).await?;
    manual(&e, 2, false, at + 1).await?;
    pump(&e, at + 2).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    manual(&e, 1, true, at + 3).await?;
    pump(&e, at + 3).await?;
    assert!(!state(&e).await?.manual_closed);
    manual(&e, 3, true, at + 4).await?;
    pump(&e, at + 4).await?;
    manual(&e, 4, true, at + 5).await?;
    pump(&e, at + 5).await?;
    assert_eq!(state(&e).await?.previous, baseline());
    manual(&e, 5, false, at + 6).await?;
    pump(&e, at + 6).await?;
    assert_eq!(api.calls("setChatPermissions").len(), 2);
    assert_eq!(api.permissions(), baseline());
    Ok(())
}
#[tokio::test]
async fn both_manual_and_night_causes_must_end_before_restoring() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    tick(&e, at).await?;
    manual(&e, 1, true, at + 1).await?;
    tick(&e, at + 9 * 3600).await?;
    assert!(state(&e).await?.closed);
    manual(&e, 2, false, at + 9 * 3600 + 1).await?;
    pump(&e, at + 9 * 3600 + 1).await?;
    assert!(!state(&e).await?.closed);
    tick(&e, at + 86400).await?;
    manual(&e, 3, false, at + 86401).await?;
    pump(&e, at + 86401).await?;
    assert!(state(&e).await?.closed);
    assert_eq!(api.calls("setChatPermissions").len(), 3);
    tick(&e, at + 86400 + 9 * 3600).await?;
    assert_eq!(api.permissions(), baseline());
    Ok(())
}
#[tokio::test]
async fn expired_night_work_is_rechecked_before_platform_call() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, true).await?;
    schedule_once(&e, at).await?;
    pump(&e, at + 9 * 3600).await?;
    tick(&e, at + 9 * 3600 + 30).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}
#[tokio::test]
async fn saved_receipt_and_baseline_survive_actual_pool_close_and_reopen() -> Result<()> {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite:///private/tmp/gouer-group-{}.sqlite?mode=rwc",
            uuid::Uuid::new_v4()
        )
    });
    let (mut e, api) = setup_url(&url).await?;
    let at = night_at();
    night(&e, true, false).await?;
    schedule_once(&e, at).await?;
    let job = e.db.claim_job(&e.tenant, at).await?.unwrap();
    let prepared = group::prepare(&e, &job, &serde_json::from_value(job.body.clone())?, at)
        .await?
        .unwrap();
    let response = api
        .call("setChatPermissions", prepared.body.clone())
        .await?;
    delivery::received(&e.db, &job, &response, at).await?;
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    assert!(!state(&e).await?.closed);
    pump(&e, at + 9 * 3600).await?;
    assert!(state(&e).await?.closed);
    tick(&e, at + 9 * 3600 + 1).await?;
    assert_eq!(api.permissions(), baseline());
    assert_eq!(api.calls("setChatPermissions").len(), 2);
    Ok(())
}
#[tokio::test]
async fn unknown_outcome_blocks_automatic_repeats_and_preserves_evidence() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    api.fail("setChatPermissions", Failure::Unknown);
    manual(&e, 1, true, at).await?;
    pump(&e, at).await?;
    assert!(!state(&e).await?.closed);
    assert_eq!(api.permissions()["can_send_messages"], false);
    manual(&e, 2, false, at + 1).await?;
    tick(&e, at + 9 * 3600).await?;
    assert_eq!(api.calls("setChatPermissions").len(), 1);
    let status: String = sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
        .bind(state(&e).await?.transition)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(status, "uncertain");
    assert_eq!(state(&e).await?.previous, baseline());
    Ok(())
}
#[tokio::test]
async fn rejected_change_notifies_only_after_a_new_confirmed_success() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    e.db.put_settings(
        &e.scope(CHAT),
        "toggle",
        &Toggle {
            enabled: true,
            close_notice: Some(Content {
                text: "已關群".into(),
                ..Default::default()
            }),
            open_notice: Some(Content {
                text: "已開群".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await?;
    api.fail("setChatPermissions", Failure::Rejected);
    manual(&e, 1, true, at).await?;
    pump(&e, at).await?;
    tick(&e, at + 60).await?;
    assert_eq!(api.calls("setChatPermissions").len(), 1);
    assert!(api.calls("sendMessage").is_empty());
    manual(&e, 2, true, at + 61).await?;
    pump(&e, at + 61).await?;
    assert_eq!(api.calls("sendMessage")[0]["text"], "已關群");
    manual(&e, 3, false, at + 62).await?;
    pump(&e, at + 62).await?;
    assert_eq!(api.calls("sendMessage")[1]["text"], "已開群");
    tick(&e, at + 90).await?;
    assert_eq!(api.calls("sendMessage").len(), 2);
    Ok(())
}
#[tokio::test]
async fn rate_limited_request_can_be_cancelled_before_retry() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    api.fail("setChatPermissions", Failure::Rate);
    manual(&e, 1, true, at).await?;
    pump(&e, at).await?;
    manual(&e, 2, false, at + 1).await?;
    pump(&e, at + 10).await?;
    assert_eq!(api.calls("setChatPermissions").len(), 1);
    assert_eq!(api.permissions(), baseline());
    Ok(())
}
#[tokio::test]
async fn revoked_actor_or_bot_cannot_change_group_permissions() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    manual(&e, 1, true, at).await?;
    // The owner takes 1 off 授權名單 before the queued change runs (1.1: the
    // actor's own rights no longer matter, the owner's authorization does).
    gouer::bot::operators::remove(&e.db, &e.tenant, 1).await?;
    pump(&e, at).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    let ordinary: Update = serde_json::from_value(
        json!({"update_id":19,"message":{"message_id":19,"date":at,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":"hello"}}),
    )?;
    let effects = e.handle(&ordinary, at).await?;
    assert!(
        effects
            .iter()
            .all(|effect| effect.body.get("_group_delete").is_none())
    );
    let callback: Update = serde_json::from_value(
        json!({"update_id":20,"callback_query":{"id":"20","from":{"id":1,"first_name":"Admin"},"data":"f:-1001:night:enabled","message":{"message_id":1,"date":at,"chat":{"id":1,"type":"private"}}}}),
    )?;
    assert!(e.handle(&callback, at + 1).await.is_err());
    let value: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert!(!value.enabled);
    gouer::bot::operators::add(&e.db, &e.tenant, 1, 1, at).await?;
    api.members
        .lock()
        .unwrap()
        .insert(99, json!({"status":"member"}));
    assert!(manual(&e, 1, true, at + 2).await.is_err());
    Ok(())
}
#[tokio::test]
async fn closed_group_messages_and_edits_never_reply_or_credit_and_stale_deletes_cancel()
-> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &points::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "keywords",
        &vec![Keyword {
            id: "k".into(),
            keywords: vec!["hello".into()],
            exact: true,
            enabled: true,
            case_sensitive: false,
            content: Content {
                text: "reply".into(),
                ..Default::default()
            },
        }],
    )
    .await?;
    for (i, key) in ["message", "edited_message"].iter().enumerate() {
        let mut data = json!({"update_id":10+i});
        data[*key] = json!({"message_id":1,"date":at,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":"hello"});
        let effects = e.handle(&serde_json::from_value(data)?, at).await?;
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].method, "deleteMessage");
        queue(&e, &effects, at).await?;
    }
    let count: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM point_entries WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(count, 0);
    api.members
        .lock()
        .unwrap()
        .insert(42, json!({"status":"administrator"}));
    pump(&e, at).await?;
    assert!(api.calls("deleteMessage").is_empty());
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}
#[tokio::test]
async fn manual_open_during_inflight_close_is_reconciled_after_receipt() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    manual(&e, 1, true, at).await?;
    let job = e.db.claim_job(&e.tenant, at).await?.unwrap();
    api.pause.store(true, Ordering::SeqCst);
    let copy = e.clone();
    let running = tokio::spawn(async move { execute_job_at(&copy, &job, at).await });
    api.entered.notified().await;
    manual(&e, 2, false, at + 1).await?;
    api.resume.notify_one();
    running.await??;
    assert!(state(&e).await?.closed);
    assert!(!state(&e).await?.manual_closed);
    tick(&e, at + 2).await?;
    assert_eq!(api.permissions(), baseline());
    assert_eq!(api.calls("setChatPermissions").len(), 2);
    Ok(())
}
#[tokio::test]
async fn concurrent_schedulers_coalesce_and_groups_remain_isolated() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    let (a, b) = tokio::join!(schedule_once(&e, at), schedule_once(&e, at));
    a?;
    b?;
    pump(&e, at).await?;
    assert_eq!(api.calls("setChatPermissions").len(), 1);
    assert!(!group::wants_closed(&e.db, &e.scope(-1002), at).await?);
    let mut other = e.clone();
    other.tenant = uuid::Uuid::new_v4().simple().to_string();
    assert!(!group::wants_closed(&other.db, &other.scope(CHAT), at).await?);
    Ok(())
}
#[tokio::test]
async fn read_only_preflight_errors_retry_but_false_receipts_never_confirm() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    manual(&e, 1, true, at).await?;
    api.fail("getChat", Failure::Unknown);
    pump(&e, at).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    api.fail("setChatPermissions", Failure::False);
    pump(&e, at + 5).await?;
    assert!(!state(&e).await?.closed);
    let row: (String, String) =
        sqlx::query_as(&e.db.sql("SELECT state,result FROM jobs WHERE id=?"))
            .bind(state(&e).await?.transition)
            .fetch_one(&e.db.pool)
            .await?;
    assert_eq!(row.0, "uncertain");
    assert_eq!(serde_json::from_str::<Value>(&row.1)?["response"], false);
    Ok(())
}

#[tokio::test]
async fn explicit_observation_resolves_only_a_matching_uncertain_result_without_resending()
-> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    api.fail("setChatPermissions", Failure::Unknown);
    manual(&e, 1, true, at).await?;
    pump(&e, at).await?;
    let source = state(&e).await?.transition;
    let waiting = group::verify_current(&e, &e.scope(CHAT), 1, "zh-CN", at + 30).await?;
    assert!(waiting.contains("等待"));
    let expected = api.permissions();
    let mut changed = expected.clone();
    changed["can_invite_users"] = json!(false);
    api.permissions.lock().unwrap().insert(CHAT, changed);
    assert!(
        group::verify_current(&e, &e.scope(CHAT), 1, "zh-CN", at + 200)
            .await?
            .contains("不一致")
    );
    assert!(!state(&e).await?.closed);
    api.permissions.lock().unwrap().insert(CHAT, expected);
    group::verify_current(&e, &e.scope(CHAT), 1, "zh-CN", at + 201).await?;
    assert!(state(&e).await?.closed);
    let result: String = sqlx::query_scalar(&e.db.sql("SELECT result FROM jobs WHERE id=?"))
        .bind(source)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&result)?["verification"]["original_outcome"],
        "uncertain"
    );
    manual(&e, 2, false, at + 202).await?;
    pump(&e, at + 202).await?;
    assert_eq!(api.permissions(), baseline());
    assert_eq!(api.calls("setChatPermissions").len(), 2);
    Ok(())
}

// 禁止媒體 (09-27): a night may stop only media, text still goes.
const MEDIA_KEYS: [&str; 7] = [
    "can_send_audios",
    "can_send_documents",
    "can_send_photos",
    "can_send_videos",
    "can_send_video_notes",
    "can_send_voice_notes",
    "can_send_other_messages",
];
async fn media_night(e: &Engine, notify: bool) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "night",
        &Night {
            enabled: true,
            notify,
            mode: "media".into(),
            ..Default::default()
        },
    )
    .await
}
fn member_post(id: i64, at: i64, media: bool) -> Update {
    let mut message = json!({"message_id":id,"date":at,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":42,"first_name":"Member"}});
    if media {
        message["photo"] = json!([{"file_id":"p","file_unique_id":"p","width":1,"height":1}]);
    } else {
        message["text"] = json!("hello");
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn said(api: &Api, index: usize) -> String {
    api.calls("sendMessage")[index]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}
#[tokio::test]
async fn a_no_media_night_stops_only_media_and_gives_it_back() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    media_night(&e, true).await?;
    tick(&e, at).await?;
    let applied = state(&e).await?;
    assert!(applied.closed && applied.media_only);
    let during = api.permissions();
    for key in MEDIA_KEYS {
        assert_eq!(during[key], false, "{key}");
    }
    // Text, polls and link previews as they were.
    assert_eq!(during["can_send_messages"], true);
    assert_eq!(during["can_send_polls"], true);
    assert_eq!(during["can_add_web_page_previews"], false);
    assert!(said(&api, 0).contains("暫停發送媒體"), "{}", said(&api, 0));
    // Text stays; a photo goes, and still goes when its deletion runs.
    let effects = e.handle(&member_post(30, at, false), at).await?;
    assert!(effects.iter().all(|x| x.method != "deleteMessage"));
    let effects = e.handle(&member_post(31, at, true), at).await?;
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].body["_group_delete"]["media"], true);
    queue(&e, &effects, at).await?;
    pump(&e, at).await?;
    assert_eq!(api.calls("deleteMessage").len(), 1);
    // An administrator's own change meanwhile stays afterwards.
    let mut changed = api.permissions();
    changed["can_send_polls"] = json!(false);
    api.permissions.lock().unwrap().insert(CHAT, changed);
    tick(&e, at + 9 * 3600).await?;
    assert!(!state(&e).await?.closed);
    let mut expected = baseline();
    expected["can_send_polls"] = json!(false);
    assert_eq!(api.permissions(), expected);
    assert!(
        said(&api, 1).contains("夜間限制已結束"),
        "{}",
        said(&api, 1)
    );
    Ok(())
}
#[tokio::test]
async fn closing_by_hand_in_a_no_media_night_stops_everything_until_opened() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    media_night(&e, false).await?;
    tick(&e, at).await?;
    manual(&e, 1, true, at + 1).await?;
    pump(&e, at + 1).await?;
    let applied = state(&e).await?;
    assert!(applied.closed && !applied.media_only);
    assert_eq!(applied.previous, baseline());
    let closed = api.permissions();
    assert_eq!(closed["can_send_messages"], false);
    assert_eq!(closed["can_send_polls"], false);
    assert!(group::blocks(&e.db, &e.scope(CHAT), false, at + 1).await?);
    // Opened by hand while the night goes on: back to media only.
    manual(&e, 2, false, at + 2).await?;
    pump(&e, at + 2).await?;
    let applied = state(&e).await?;
    assert!(applied.closed && applied.media_only);
    let media_only = api.permissions();
    assert_eq!(media_only["can_send_messages"], true);
    assert_eq!(media_only["can_send_polls"], true);
    assert_eq!(media_only["can_send_videos"], false);
    assert!(!group::blocks(&e.db, &e.scope(CHAT), false, at + 2).await?);
    assert!(group::blocks(&e.db, &e.scope(CHAT), true, at + 2).await?);
    tick(&e, at + 9 * 3600).await?;
    assert_eq!(api.permissions(), baseline());
    assert_eq!(api.calls("setChatPermissions").len(), 4);
    Ok(())
}
#[tokio::test]
async fn switching_the_mode_in_the_night_changes_what_is_stopped() -> Result<()> {
    let (e, api) = setup().await?;
    let at = night_at();
    night(&e, true, false).await?;
    tick(&e, at).await?;
    assert_eq!(api.permissions()["can_send_messages"], false);
    let click = |id: i64, data: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"callback_query":{"id":id.to_string(),
            "from":{"id":1,"first_name":"Admin"},"data":data,
            "message":{"message_id":1,"date":at,"chat":{"id":1,"type":"private"}}}}))
        .unwrap()
    };
    let page = e.handle(&click(40, "m:-1001:night"), at).await?;
    let buttons = page
        .iter()
        .filter_map(|x| x.body.get("reply_markup"))
        .map(Value::to_string)
        .collect::<String>();
    assert!(
        buttons.contains("s:-1001:night:mode:all") && buttons.contains("s:-1001:night:mode:media"),
        "{buttons}"
    );
    e.handle(&click(41, "s:-1001:night:mode:media"), at).await?;
    let value: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert!(value.media_only());
    tick(&e, at + 60).await?;
    let now = api.permissions();
    assert_eq!(now["can_send_messages"], true);
    assert_eq!(now["can_send_videos"], false);
    assert!(state(&e).await?.media_only);
    e.handle(&click(42, "s:-1001:night:mode:all"), at + 90)
        .await?;
    tick(&e, at + 120).await?;
    assert_eq!(api.permissions()["can_send_messages"], false);
    assert!(!state(&e).await?.media_only);
    tick(&e, at + 9 * 3600).await?;
    assert_eq!(api.permissions(), baseline());
    Ok(())
}
#[test]
fn groups_that_never_chose_a_mode_keep_their_saved_policy() -> Result<()> {
    // The saved policy compares the night settings as written; 全員禁言 is left
    // out, so a policy saved before 09-27 still matches.
    assert!(!serde_json::to_string(&Night::default())?.contains("mode"));
    let chosen = Night {
        mode: "media".into(),
        ..Default::default()
    };
    assert!(serde_json::to_string(&chosen)?.contains("\"mode\":\"media\""));
    // The group state is saved every half minute: unchanged text unless a
    // 禁止媒體 night is applied.
    assert!(!serde_json::to_string(&State::default())?.contains("media_only"));
    let media = State {
        closed: true,
        media_only: true,
        ..Default::default()
    };
    assert!(serde_json::to_string(&media)?.contains("\"media_only\":true"));
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R66) ------------------------------------------

#[test]
fn a_night_can_start_and_end_on_the_minute() -> Result<()> {
    let night = Night {
        enabled: true,
        start_hour: 23,
        start_minute: 30,
        end_hour: 7,
        end_minute: 15,
        timezone: "Asia/Taipei".into(),
        ..Default::default()
    };
    // Taipei is UTC+8: 23:30 there is 15:30 UTC.
    let at = |time: &str| {
        chrono::DateTime::parse_from_rfc3339(&format!("2026-09-23T{time}:00+08:00"))
            .unwrap()
            .timestamp()
    };
    assert!(!night.closed(at("23:29"))?);
    assert!(night.closed(at("23:30"))?);
    assert!(night.closed(at("02:00"))?);
    assert!(night.closed(at("07:14"))?);
    assert!(!night.closed(at("07:15"))?);
    assert_eq!(night.window(), (23 * 60 + 30, 7 * 60 + 15));
    // Within one day too, and the same minute twice is no night.
    let day = Night {
        start_hour: 12,
        start_minute: 5,
        end_hour: 12,
        end_minute: 50,
        ..night.clone()
    };
    assert!(day.closed(at("12:30"))? && !day.closed(at("12:50"))?);
    let none = Night {
        end_hour: 23,
        end_minute: 30,
        ..night
    };
    assert!(!none.closed(at("23:45"))?);
    // A night on the hour is written as before: its saved policy still
    // matches (the minutes are left out when 0).
    let text = serde_json::to_string(&Night::default())?;
    assert!(!text.contains("minute"), "{text}");
    Ok(())
}

#[tokio::test]
async fn the_night_window_is_typed_to_the_minute_and_applies_without_a_restart() -> Result<()> {
    let (e, _) = setup().await?;
    let at = night_at();
    let click = |id: i64, data: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"callback_query":{"id":id.to_string(),
            "from":{"id":1,"first_name":"Admin"},"data":data,
            "message":{"message_id":1,"date":at,"chat":{"id":1,"type":"private"}}}}))
        .unwrap()
    };
    let typed = |id: i64, text: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":at,
            "chat":{"id":1,"type":"private"},"from":{"id":1,"first_name":"Admin"},"text":text}}))
        .unwrap()
    };
    let shown = |effects: &[Effect]| {
        effects
            .iter()
            .filter(|x| x.body.get("reply_markup").is_some())
            .map(|x| format!("{}{}", x.body["text"], x.body["reply_markup"]))
            .collect::<String>()
    };
    // The reference bot's 「请重新开启夜间模式才能生效」 did not hold here.
    let page = shown(&e.handle(&click(1, "m:-1001:night"), at).await?);
    assert!(
        page.contains("約半分鐘內自動生效") && !page.contains("才能生效"),
        "{page}"
    );
    assert!(page.contains("時間段: 23:00 到 07:00"), "{page}");
    let prompt = shown(
        &e.handle(&click(2, "f:-1001:night:start_hour:time"), at)
            .await?,
    );
    assert!(prompt.contains("23:30"), "{prompt}");
    let page = shown(&e.handle(&typed(3, "23:30"), at).await?);
    let saved: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert_eq!((saved.start_hour, saved.start_minute), (23, 30));
    assert!(page.contains("時間段: 23:30 到 07:00"), "{page}");
    // No preset is marked for 23:30; the end, typed with a full-width colon.
    assert!(!page.contains("✅ 23:00"), "{page}");
    e.handle(&click(4, "f:-1001:night:end_hour:time"), at)
        .await?;
    e.handle(&typed(5, "7：15"), at).await?;
    let saved: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert_eq!((saved.end_hour, saved.end_minute), (7, 15));
    // A preset is on the hour.
    e.handle(&click(6, "p:-1001:night:start_hour:22:time"), at)
        .await?;
    let saved: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert_eq!((saved.start_hour, saved.start_minute), (22, 0));
    // Not a time: refused, the window stays.
    for (id, text) in [(7, "25:00"), (9, "23:5"), (11, "abc"), (13, "23:60")] {
        e.handle(&click(id, "f:-1001:night:start_hour:time"), at)
            .await?;
        assert!(e.handle(&typed(id + 1, text), at).await.is_err(), "{text}");
    }
    let saved: Night = e.db.settings(&e.scope(CHAT), "night").await?;
    assert_eq!((saved.start_hour, saved.start_minute), (22, 0));
    for (text, clock) in [
        ("23:30", (23, 30)),
        ("7", (7, 0)),
        ("07:05", (7, 5)),
        ("0：00", (0, 0)),
    ] {
        assert_eq!(
            gouer::bot::settings::parse_clock(text),
            Some(clock),
            "{text}"
        );
    }
    // A half-hour zone reads as one on the page.
    e.db.put_settings(
        &e.scope(CHAT),
        "night",
        &Night {
            timezone: "Asia/Kolkata".into(),
            ..Default::default()
        },
    )
    .await?;
    let page = shown(&e.handle(&click(15, "m:-1001:night"), at).await?);
    assert!(page.contains("UTC+5:30"), "{page}");
    Ok(())
}

// ---- 10-26 群名同步 ------------------------------------------------------

async fn stored_title(e: &Engine, chat: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .fetch_optional(&e.db.pool)
    .await?)
}
fn said_in(id: i64, chat: i64, title: &str, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":night_at(),
        "chat":{"id":chat,"type":"supergroup","title":title},
        "from":{"id":5,"first_name":"M"},"text":"大家好"});
    if let (Some(message), Some(extra)) = (message.as_object_mut(), extra.as_object()) {
        message.remove("text");
        message.extend(extra.clone());
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}

/// The user (10-26): a group renamed in Telegram kept its old name in the
/// bot's group list. The record follows the title the group's messages
/// carry, and the rename notice itself.
#[tokio::test]
async fn a_renamed_group_takes_its_new_title() -> Result<()> {
    let (e, _api) = setup().await?;
    let at = night_at();
    assert_eq!(stored_title(&e, CHAT).await?.as_deref(), Some("test"));
    // An ordinary message already carries the group's current title (the
    // rename happened before this version, or its notice was missed).
    e.handle(
        &said_in(1, CHAT, "改過的群名", json!({"text":"大家好"})),
        at,
    )
    .await?;
    assert_eq!(stored_title(&e, CHAT).await?.as_deref(), Some("改過的群名"));
    // The rename notice.
    e.handle(
        &said_in(
            2,
            CHAT,
            "第三個名字",
            json!({"new_chat_title":"第三個名字"}),
        ),
        at,
    )
    .await?;
    assert_eq!(stored_title(&e, CHAT).await?.as_deref(), Some("第三個名字"));
    // Blank titles leave the record alone; a group the bot is not bound
    // to gets no record from its messages.
    e.handle(&said_in(3, CHAT, " ", json!({"text":"hi"})), at)
        .await?;
    assert_eq!(stored_title(&e, CHAT).await?.as_deref(), Some("第三個名字"));
    e.handle(&said_in(4, -1999, "別的群", json!({"text":"hi"})), at)
        .await?;
    assert_eq!(stored_title(&e, -1999).await?, None);
    // Renamed back to a name seen before: still written.
    e.handle(&said_in(5, CHAT, "改過的群名", json!({"text":"hi"})), at)
        .await?;
    assert_eq!(stored_title(&e, CHAT).await?.as_deref(), Some("改過的群名"));
    Ok(())
}
