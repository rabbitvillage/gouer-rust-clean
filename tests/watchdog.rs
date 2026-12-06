//! Background-loop watchdog (R73): supervised loops restarted after a panic or
//! a stall, readiness from heartbeats and the inbox backlog, updates and jobs
//! whose panics and hangs are contained, and the self-exit clock.
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    config::Mode,
    db::{self, Database, now, now_millis},
    model::{Effect, Update},
    moderation::ai::{self, Models, Service, ServiceConfig},
    runtime::{self, Pace},
    supervisor::{
        Beat, LeaseVerdict, Limits, Policy, Watch, WatchdogState, lease_verdict, readiness,
        supervise,
    },
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const CHAT: i64 = -1001;
/// Once armed, any call for this chat panics (a bug deep in a handler).
const PANIC_CHAT: i64 = -1009;
/// Once armed, any call for this chat never answers.
const HANG_CHAT: i64 = -1008;
const OWNER: i64 = 2;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    armed: AtomicBool,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        if self.armed.load(Ordering::SeqCst) {
            if chat == PANIC_CHAT {
                // Chinese in the message, like an unwrap on one of the
                // project's own errors: never shown to the user as such.
                panic!("boom in {method}：你沒有此群組的操作權限。");
            }
            if chat == HANG_CHAT {
                std::future::pending::<()>().await;
            }
        }
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
                }
                user => json!({"status":"member","user":{"id":user}}),
            },
            "getChat" => json!({"id":chat,"type":"supergroup","title":"測試群"}),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "sendMessage" => json!({"message_id":500,"date":now(),"chat":{"id":chat}}),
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
    for chat in [CHAT, PANIC_CHAT, HANG_CHAT] {
        e.bind(chat, OWNER).await?;
    }
    api.armed.store(true, Ordering::SeqCst);
    Ok((e, api))
}
/// Millisecond-scale supervision for tests: restarts after 10 to 50 ms.
fn quick(stall_after: Duration, budget: usize, give_up: bool) -> Policy {
    Policy {
        stall_after,
        budget,
        window: Duration::from_secs(600),
        backoff: Duration::from_millis(10),
        backoff_max: Duration::from_millis(50),
        give_up,
    }
}
/// Wait up to five seconds for `done`.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
/// Runtime events of the tenant (chat 0) with this action, oldest first.
async fn events(db: &Database, tenant: &str, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND chat_id=0 AND action=? ORDER BY created_at",
    ))
    .bind(tenant)
    .bind(action)
    .fetch_all(&db.pool)
    .await?;
    rows.iter()
        .map(|body| Ok(serde_json::from_str(body)?))
        .collect()
}
/// A loop that touches its heartbeat every 10 ms until cancelled.
async fn healthy(beat: Beat, cancel: CancellationToken) {
    while !cancel.is_cancelled() {
        beat.touch();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn command(id: i64, chat: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":now(),"chat":{"id":chat,"type":"supergroup"},"from":{"id":OWNER,"first_name":"O"},"text":text,"entities":[{"type":"bot_command","offset":0,"length":text.len()}]}})).unwrap()
}
async fn inbox(e: &Engine, update: i64) -> Result<(String, i64)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state, attempts FROM inbox WHERE tenant=? AND update_id=?"),
    )
    .bind(&e.tenant)
    .bind(update)
    .fetch_one(&e.db.pool)
    .await?)
}
async fn job(e: &Engine, id: &str) -> Result<(String, String)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state, last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(id)
    .fetch_one(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn a_panicking_loop_is_restarted_and_recorded() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Arc::new(Watch::new(Some(e.db.clone()), &e.tenant));
    let cancel = CancellationToken::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let (counter, stop) = (runs.clone(), cancel.clone());
    let handle = supervise(
        "work",
        quick(Duration::from_secs(60), 5, false),
        watch.clone(),
        cancel.clone(),
        move |beat| {
            let run = counter.fetch_add(1, Ordering::SeqCst);
            let stop = stop.clone();
            async move {
                if run == 0 {
                    panic!("boom");
                }
                healthy(beat, stop).await;
            }
        },
    );
    // Restarted once, after the event was written.
    eventually("the restart", || runs.load(Ordering::SeqCst) == 2).await;
    assert_eq!(watch.restarts("work"), 1);
    let panics = events(&e.db, &e.tenant, "runtime_panic").await?;
    assert_eq!(panics.len(), 1, "{panics:?}");
    assert_eq!(panics[0]["task"], "work");
    assert!(panics[0]["detail"].as_str().unwrap().contains("boom"));
    assert_eq!(panics[0]["restarts"], 1);
    assert!(panics[0]["version"].is_string());
    // The second run keeps going.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert!(watch.stalled().is_empty());
    // Cancelled: the supervisor ends with its loop and starts no other.
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle).await??;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(watch.restarts("work"), 1);
    assert!(watch.fatal().is_none());
    Ok(())
}

#[tokio::test]
async fn a_stalled_loop_fails_readiness_then_is_restarted() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Arc::new(Watch::new(Some(e.db.clone()), &e.tenant));
    watch.polled.touch();
    let limits = Limits::default();
    let cancel = CancellationToken::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let (counter, stop) = (runs.clone(), cancel.clone());
    // Waits half a second before restarting, so readiness can see the stall.
    let policy = Policy {
        backoff: Duration::from_millis(500),
        backoff_max: Duration::from_secs(1),
        ..quick(Duration::from_millis(300), 5, false)
    };
    let handle = supervise("work", policy, watch.clone(), cancel.clone(), move |beat| {
        let run = counter.fetch_add(1, Ordering::SeqCst);
        let stop = stop.clone();
        async move {
            if run == 0 {
                // One touch, then stuck forever at an await point.
                beat.touch();
                std::future::pending::<()>().await;
            }
            healthy(beat, stop).await;
        }
    });
    let ready = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(ready.ready, "{:?}", ready.reasons);
    // Stuck: readiness fails and names the loop, a failure a restart can fix.
    let deadline = Instant::now() + Duration::from_secs(5);
    let stuck = loop {
        let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
        if now.reasons.iter().any(|r| r == "work stalled") {
            break now;
        }
        assert!(Instant::now() < deadline, "the stall was never reported");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(!stuck.ready && stuck.restartable_failure);
    assert_eq!(stuck.body["loops"]["work"]["stalled"], true);
    // Aborted and restarted.
    eventually("the restart", || runs.load(Ordering::SeqCst) == 2).await;
    assert_eq!(watch.restarts("work"), 1);
    let stalls = events(&e.db, &e.tenant, "runtime_stall").await?;
    assert_eq!(stalls.len(), 1, "{stalls:?}");
    assert_eq!(stalls[0]["task"], "work");
    // The new run keeps its heartbeat: ready again.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
        if now.ready {
            assert_eq!(now.body["restarts"], 1);
            assert_eq!(now.body["loops"]["work"]["restarts"], 1);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "never ready again: {:?}",
            now.reasons
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle).await??;
    Ok(())
}

#[tokio::test]
async fn repeated_crashes_give_up_and_stop_the_service_when_exit_is_enabled() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Arc::new(Watch::new(Some(e.db.clone()), &e.tenant));
    watch.polled.touch();
    let cancel = CancellationToken::new();
    let handle = supervise(
        "work",
        quick(Duration::from_secs(60), 3, true),
        watch.clone(),
        cancel.clone(),
        |_| async { panic!("crash") },
    );
    // Three restarts, then the fourth failure uses the budget up.
    eventually("the supervisor to stop the service", || {
        cancel.is_cancelled()
    })
    .await;
    tokio::time::timeout(Duration::from_secs(5), handle).await??;
    let fatal = watch.fatal().expect("a reason to stop");
    assert!(fatal.contains("work"), "{fatal}");
    assert_eq!(watch.restarts("work"), 3);
    let giveups = events(&e.db, &e.tenant, "runtime_giveup").await?;
    assert_eq!(giveups.len(), 1, "{giveups:?}");
    assert_eq!(giveups[0]["task"], "work");
    assert_eq!(events(&e.db, &e.tenant, "runtime_panic").await?.len(), 4);
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &Limits::default()).await;
    assert!(!now.ready && now.restartable_failure);
    assert!(
        now.reasons
            .iter()
            .any(|r| r.starts_with("supervisor gave up")),
        "{:?}",
        now.reasons
    );
    Ok(())
}

#[tokio::test]
async fn repeated_crashes_keep_restarting_when_exit_is_disabled() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Arc::new(Watch::new(Some(e.db.clone()), &e.tenant));
    watch.polled.touch();
    let cancel = CancellationToken::new();
    let handle = supervise(
        "work",
        quick(Duration::from_secs(60), 3, false),
        watch.clone(),
        cancel.clone(),
        |_| async { panic!("crash") },
    );
    // Past the budget it goes on, at the slowest pace.
    eventually("restarts past the budget", || watch.restarts("work") > 4).await;
    assert!(!cancel.is_cancelled());
    assert!(watch.fatal().is_none());
    assert!(events(&e.db, &e.tenant, "runtime_giveup").await?.is_empty());
    // Readiness keeps failing meanwhile.
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &Limits::default()).await;
    assert!(!now.ready && now.restartable_failure);
    assert!(
        now.reasons.iter().any(|r| r == "work keeps failing"),
        "{:?}",
        now.reasons
    );
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle).await??;
    Ok(())
}

#[tokio::test]
async fn readiness_fails_on_an_inbox_backlog_and_recovers() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Watch::new(None, &e.tenant);
    watch.polled.touch();
    let limits = Limits {
        max_backlog: 2,
        ..Limits::default()
    };
    let at = now_millis();
    for id in 1..=3 {
        e.db.receive_at_ms(&e.tenant, &command(id, CHAT, "/manage"), at)
            .await?;
    }
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(!now.ready && now.restartable_failure);
    assert!(
        now.reasons.iter().any(|r| r.contains("backlog")),
        "{:?}",
        now.reasons
    );
    assert_eq!(now.body["backlog"]["pending"], 3);
    // One more, received 400 seconds ago: too old as well (limit 300).
    e.db.receive_at_ms(&e.tenant, &command(4, CHAT, "/manage"), at - 400_000)
        .await?;
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(
        now.reasons.iter().any(|r| r.contains("oldest")),
        "{:?}",
        now.reasons
    );
    assert!(now.body["backlog"]["oldest_seconds"].as_i64().unwrap() >= 400);
    // Worked off: ready again.
    sqlx::query(&e.db.sql("UPDATE inbox SET state='done' WHERE tenant=?"))
        .bind(&e.tenant)
        .execute(&e.db.pool)
        .await?;
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(now.ready && !now.restartable_failure, "{:?}", now.reasons);
    assert_eq!(now.body["backlog"]["pending"], 0);
    // Zero turns a check off.
    for id in 5..=7 {
        e.db.receive_at_ms(&e.tenant, &command(id, CHAT, "/manage"), at - 400_000)
            .await?;
    }
    let off = Limits {
        max_backlog: 0,
        max_backlog_age: Duration::ZERO,
        ..Limits::default()
    };
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &off).await;
    assert!(now.ready, "{:?}", now.reasons);
    Ok(())
}

#[tokio::test]
async fn readiness_keeps_the_fields_the_upgrade_checks() -> Result<()> {
    let (e, _) = setup().await?;
    let watch = Watch::new(None, &e.tenant);
    watch.register("work", Policy::new(Duration::from_secs(300), true));
    let limits = Limits::default();
    // No successful poll yet: not ready, and no restart would help.
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(!now.ready && !now.restartable_failure);
    assert_eq!(now.body["polling"], false);
    watch.polled.touch();
    let now = readiness(&e.db, &e.tenant, Mode::Polling, &watch, &limits).await;
    assert!(now.ready, "{:?}", now.reasons);
    // deploy/remote-upgrade.py checks these four.
    assert_eq!(now.body["ready"], true);
    assert_eq!(now.body["database"], true);
    assert_eq!(now.body["polling"], true);
    assert_eq!(now.body["mode"], "polling");
    assert_eq!(now.body["loops"]["work"]["restarts"], 0);
    assert_eq!(now.body["loops"]["work"]["stalled"], false);
    assert_eq!(now.body["backlog"]["pending"], 0);
    assert_eq!(now.body["restarts"], 0);
    assert_eq!(now.body["reasons"], json!([]));
    // Standby is never ready, by design.
    let standby = readiness(&e.db, &e.tenant, Mode::Standby, &watch, &limits).await;
    assert!(!standby.ready && !standby.restartable_failure);
    assert_eq!(standby.body["ready"], false);
    assert_eq!(standby.body["database"], true);
    assert_eq!(standby.body["polling"], false);
    assert_eq!(standby.body["mode"], "standby");
    Ok(())
}

#[tokio::test]
async fn a_panicking_update_is_retried_then_failed_without_stopping_its_page() -> Result<()> {
    let (e, api) = setup().await?;
    let at = now_millis();
    e.db.receive_at_ms(&e.tenant, &command(1, PANIC_CHAT, "/manage"), at)
        .await?;
    e.db.receive_at_ms(&e.tenant, &command(2, CHAT, "/manage"), at)
        .await?;
    let (wake, cancel) = (tokio::sync::Notify::new(), CancellationToken::new());
    for attempt in 1..=3 {
        runtime::process_pending(&e, &wake, &cancel).await?;
        // The other group's update went through on the first page.
        assert_eq!(inbox(&e, 2).await?.0, "done");
        let (state, attempts) = inbox(&e, 1).await?;
        assert_eq!(attempts, attempt);
        assert_eq!(state, if attempt < 3 { "pending" } else { "failed" });
    }
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, b)| b["chat_id"] == CHAT)
    );
    let panics = events(&e.db, &e.tenant, "runtime_panic").await?;
    assert_eq!(panics.len(), 3, "{panics:?}");
    assert_eq!(panics[0]["task"], "update");
    assert!(panics[0]["detail"].as_str().unwrap().contains("boom"));
    // The panic's own text stays in the log and the event, out of any reply.
    let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE tenant=?"))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    assert!(
        bodies
            .iter()
            .all(|b| !b.contains("panicked") && !b.contains("boom")),
        "{bodies:?}"
    );
    // Nothing left for the next page.
    assert_eq!(runtime::process_pending(&e, &wake, &cancel).await?, 0);
    Ok(())
}

#[tokio::test]
async fn an_update_that_takes_the_work_loop_down_still_uses_up_its_retries() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.receive_at_ms(&e.tenant, &command(1, HANG_CHAT, "/manage"), now_millis())
        .await?;
    let (wake, cancel, beat, pace) = (
        tokio::sync::Notify::new(),
        CancellationToken::new(),
        Beat::default(),
        Pace::default(),
    );
    // Its own three-minute limit never fires: each time the whole page is
    // dropped midway, as when the supervisor aborts the work loop or the
    // process ends (stuck outside an await point).
    for attempt in 1..=3 {
        let page = runtime::process_pending_with(&e, &wake, &cancel, &beat, &pace);
        assert!(
            tokio::time::timeout(Duration::from_millis(300), page)
                .await
                .is_err()
        );
        assert_eq!(inbox(&e, 1).await?, ("pending".to_string(), attempt));
    }
    // The fourth pickup gives it up instead of running it again.
    let page = runtime::process_pending_with(&e, &wake, &cancel, &beat, &pace);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), page).await??,
        1
    );
    assert_eq!(inbox(&e, 1).await?, ("failed".to_string(), 3));
    assert_eq!(runtime::process_pending(&e, &wake, &cancel).await?, 0);
    Ok(())
}

#[tokio::test]
async fn an_update_that_never_finishes_times_out_and_is_retried() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.receive_at_ms(&e.tenant, &command(1, HANG_CHAT, "/manage"), now_millis())
        .await?;
    let pace = Pace {
        update_timeout: Duration::from_millis(200),
        ..Pace::default()
    };
    let beat = Beat::default();
    let started = Instant::now();
    let handled = runtime::process_pending_with(
        &e,
        &tokio::sync::Notify::new(),
        &CancellationToken::new(),
        &beat,
        &pace,
    )
    .await?;
    assert_eq!(handled, 1);
    assert!(started.elapsed() < Duration::from_secs(1));
    // Counted as a failed attempt, kept for the bounded retry.
    assert_eq!(inbox(&e, 1).await?, ("pending".to_string(), 1));
    // The work loop's heartbeat moved on after the update.
    assert!(beat.age().is_some_and(|age| age < Duration::from_secs(1)));
    let stalls = events(&e.db, &e.tenant, "runtime_stall").await?;
    assert_eq!(stalls.len(), 1, "{stalls:?}");
    assert_eq!(stalls[0]["task"], "update");
    Ok(())
}

#[tokio::test]
async fn a_panicking_job_is_marked_uncertain_and_the_lane_goes_on() -> Result<()> {
    let (e, api) = setup().await?;
    let at = now();
    let (first, second) = (format!("{}:a", e.tenant), format!("{}:b", e.tenant));
    for (id, chat) in [(&first, PANIC_CHAT), (&second, CHAT)] {
        e.db.enqueue(
            id,
            &e.scope(chat),
            "telegram",
            &serde_json::to_value(Effect::message(chat, "hello"))?,
            at,
        )
        .await?;
    }
    let mut lane = vec![];
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        lane.push(job);
    }
    assert_eq!(
        lane.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
        [first.as_str(), second.as_str()]
    );
    api.calls.lock().unwrap().clear();
    runtime::execute_lane(&e, lane).await;
    // The send that panicked may or may not have gone out: never resent blindly.
    let (state, error) = job(&e, &first).await?;
    assert_eq!(state, "uncertain");
    assert!(error.contains("panicked"), "{error}");
    // The lane went on.
    assert_eq!(job(&e, &second).await?.0, "done");
    assert_eq!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == "sendMessage" && b["chat_id"] == CHAT)
            .count(),
        1
    );
    let panics = events(&e.db, &e.tenant, "runtime_panic").await?;
    assert_eq!(panics.len(), 1);
    assert_eq!(panics[0]["task"], "job");
    // Model calls run beside the lanes, contained the same way.
    assert!(runtime::off_lane("ai_review"));
    assert!(!runtime::off_lane("telegram"));
    Ok(())
}

/// AI models that never answer.
struct Silent;
#[async_trait]
impl Models for Silent {
    fn screen_model(&self) -> String {
        "jev".into()
    }
    fn review_models(&self) -> Vec<String> {
        vec!["slow".into()]
    }
    async fn screen(&self, _: &str) -> Option<f64> {
        std::future::pending().await
    }
    async fn review(&self, _: &str, _: &str) -> Option<(bool, i64, String)> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_job_that_ran_out_of_time_leaves_a_newer_claim_alone() -> Result<()> {
    let (e, _) = setup().await?;
    // AI review on, with models that never answer.
    let e = Engine {
        ai: Arc::new(Service::with_models([7; 32], Arc::new(Silent))),
        ..e
    };
    let service = ServiceConfig {
        enabled: true,
        key: e.ai.seal(&e.tenant, "sk-test-key-0000")?,
        key_hint: "0000".into(),
        ..Default::default()
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &service)
        .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "ai",
        &ai::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let at = now();
    let id = format!("{}:ai:{CHAT}:7", e.tenant);
    let message = json!({"message_id":7,"date":at,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":42,"first_name":"M"},"text":"hello"});
    e.db.enqueue(
        &id,
        &e.scope(CHAT),
        "ai_review",
        &json!({"message":message,"text":"hello"}),
        at,
    )
    .await?;
    let first = e.db.claim_job(&e.tenant, at).await?.expect("claimed");
    let pace = Pace {
        job_timeout: Duration::from_millis(300),
        ..Pace::default()
    };
    let running = {
        let e = e.clone();
        tokio::spawn(async move { runtime::execute_lane_with(&e, vec![first], None, &pace).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Meanwhile its claim ran out and the job runner claimed it again.
    let second =
        e.db.claim_job(&e.tenant, at + 121)
            .await?
            .expect("claimed again");
    assert_eq!(second.attempts, 2);
    tokio::time::timeout(Duration::from_secs(5), running).await??;
    // The first run's time-out left the second claim as it was.
    let (state, attempts): (String, i64) = sqlx::query_as(
        &e.db
            .sql("SELECT state, attempts FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(&id)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!((state.as_str(), attempts), ("running", 2));
    assert_eq!(events(&e.db, &e.tenant, "runtime_stall").await?.len(), 1);
    // A run times out before its claim can run out.
    assert!(Pace::default().job_timeout < Duration::from_secs(db::JOB_LEASE_SECONDS as u64));
    Ok(())
}

#[tokio::test]
async fn a_job_whose_runs_never_finish_is_failed_after_five_claims() -> Result<()> {
    let (e, _) = setup().await?;
    let at = now();
    let id = format!("{}:ai:{CHAT}:8", e.tenant);
    e.db.enqueue(&id, &e.scope(CHAT), "ai_review", &json!({}), at)
        .await?;
    // Each run takes the process down before it finishes: its claim runs
    // out and the next process claims it again.
    for claim in 1..=5 {
        let job = e.db.claim_job(&e.tenant, at + 121 * (claim - 1)).await?;
        assert_eq!(job.expect("claimed").attempts, claim);
    }
    assert!(e.db.claim_job(&e.tenant, at + 121 * 5).await?.is_none());
    let (state, error) = job(&e, &id).await?;
    assert_eq!(state, "failed");
    assert!(error.contains("five runs"), "{error}");
    Ok(())
}

#[test]
fn the_watchdog_exits_only_after_a_lasting_restartable_failure() {
    let mut clock = WatchdogState::default();
    assert_eq!(clock.step(false, true, 1000, 600), None);
    assert_eq!(clock.step(false, true, 1599, 600), None);
    let reason = clock.step(false, true, 1600, 600).expect("time to exit");
    assert!(reason.contains("600"), "{reason}");
    // Ready once in between: the count starts over.
    let mut clock = WatchdogState::default();
    assert_eq!(clock.step(false, true, 1000, 600), None);
    assert_eq!(clock.step(true, false, 1300, 600), None);
    assert_eq!(clock.step(false, true, 1400, 600), None);
    assert_eq!(clock.step(false, true, 1999, 600), None);
    assert!(clock.step(false, true, 2000, 600).is_some());
    // A failure a restart cannot fix (database, platform) also starts it over.
    let mut clock = WatchdogState::default();
    assert_eq!(clock.step(false, true, 1000, 600), None);
    assert_eq!(clock.step(false, false, 1300, 600), None);
    assert_eq!(clock.step(false, true, 1400, 600), None);
    assert_eq!(clock.step(false, true, 1999, 600), None);
    // Only such failures: never.
    let mut clock = WatchdogState::default();
    for t in (0..=86_400).step_by(15) {
        assert_eq!(clock.step(false, false, t, 600), None);
    }
    // Self-exit off: never.
    let mut clock = WatchdogState::default();
    for t in (0..=86_400).step_by(15) {
        assert_eq!(clock.step(false, true, t, 0), None);
    }
}

#[test]
fn loop_thresholds_leave_room_for_the_limit_on_one_item() {
    let pace = Pace::default();
    let secs = Duration::from_secs;
    // The defaults stay as configured (300 seconds, the scheduler 900).
    assert_eq!(
        runtime::stall_threshold(secs(300), pace.update_timeout),
        secs(300)
    );
    assert_eq!(
        runtime::stall_threshold(secs(300), pace.job_timeout),
        secs(300)
    );
    assert_eq!(runtime::stall_threshold(secs(900), secs(600)), secs(900));
    // The lowest setting (60) never aborts a loop before the item's own
    // limit (update 180, job 100, scheduler round 600) has ended it.
    assert_eq!(
        runtime::stall_threshold(secs(60), pace.update_timeout),
        secs(240)
    );
    assert_eq!(
        runtime::stall_threshold(secs(60), pace.job_timeout),
        secs(160)
    );
    assert_eq!(runtime::stall_threshold(secs(180), secs(600)), secs(660));
}

#[tokio::test]
async fn a_loop_left_stuck_past_the_margin_is_overdue_for_the_last_resort() {
    let watch = Watch::new(None, "tenant");
    let beat = watch.register("work", quick(Duration::from_millis(50), 5, true));
    assert_eq!(watch.overdue(Duration::from_millis(100)), None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(watch.overdue(Duration::from_millis(100)), Some("work"));
    assert_eq!(watch.overdue(Duration::from_secs(5)), None);
    beat.touch();
    assert_eq!(watch.overdue(Duration::from_millis(100)), None);
}

#[test]
fn lease_renewal_rides_out_a_brief_database_error() {
    assert_eq!(lease_verdict(&Ok(true), 100), LeaseVerdict::Renewed);
    // Another process holds it: stop at once.
    assert_eq!(lease_verdict(&Ok(false), 0), LeaseVerdict::Lost);
    // A database error: retried while the 90-second lease still holds.
    assert_eq!(
        lease_verdict(&Err(anyhow!("database unavailable")), 0),
        LeaseVerdict::Retry
    );
    assert_eq!(
        lease_verdict(&Err(anyhow!("database unavailable")), 30),
        LeaseVerdict::Retry
    );
    assert_eq!(
        lease_verdict(&Err(anyhow!("database unavailable")), 59),
        LeaseVerdict::Retry
    );
    assert_eq!(
        lease_verdict(&Err(anyhow!("database unavailable")), 60),
        LeaseVerdict::Lost
    );
}

#[test]
fn watchdog_limits_are_validated() -> Result<()> {
    let defaults = Limits::parse(None, None, None, None)?;
    assert_eq!(defaults, Limits::default());
    assert_eq!(defaults.exit_after, Duration::ZERO);
    assert_eq!(defaults.stall, Duration::from_secs(300));
    assert_eq!(defaults.max_backlog, 5000);
    assert_eq!(defaults.max_backlog_age, Duration::from_secs(300));
    for (exit, stall, backlog, age, name) in [
        (None, Some("10"), None, None, "GOUER_STALL_SECONDS"),
        (None, Some("3601"), None, None, "GOUER_STALL_SECONDS"),
        (None, Some("5m"), None, None, "GOUER_STALL_SECONDS"),
        (Some("30"), None, None, None, "GOUER_WATCHDOG_EXIT_SECONDS"),
        (
            Some("86401"),
            None,
            None,
            None,
            "GOUER_WATCHDOG_EXIT_SECONDS",
        ),
        (None, None, Some("-1"), None, "GOUER_READY_MAX_BACKLOG"),
        (
            None,
            None,
            None,
            Some("86401"),
            "GOUER_READY_MAX_BACKLOG_AGE",
        ),
    ] {
        let error = Limits::parse(exit, stall, backlog, age).unwrap_err();
        assert!(error.to_string().contains(name), "{error}");
    }
    assert_eq!(
        Limits::parse(Some("0"), None, None, None)?.exit_after,
        Duration::ZERO
    );
    let set = Limits::parse(Some("600"), Some(" 60 "), Some("0"), Some("0"))?;
    assert_eq!(set.exit_after, Duration::from_secs(600));
    assert_eq!(set.stall, Duration::from_secs(60));
    assert_eq!((set.max_backlog, set.max_backlog_age), (0, Duration::ZERO));
    Ok(())
}
