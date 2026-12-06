use crate::{
    access::ScopedApi,
    bot::{
        api::{ApiError, BotApi, Telegram},
        engine::Engine,
        ui::hint,
    },
    config::{Config, Mode},
    content::{delivery, group, library, migration, schedule::Announcement, welcome},
    db::{Database, Job, now, now_millis},
    engagement::lottery,
    model::{Effect, Scope},
    moderation::{auth, reaction, webapp},
    supervisor::{self, Beat, Limits, Policy, Watch, WatchdogState, supervise},
};
use anyhow::{Context, Result, anyhow, bail};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{
    future::Future,
    panic::AssertUnwindSafe,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// Heartbeat thresholds of the loops with fixed paces (R73): the lease renews
/// every 20 seconds, a poll round takes at most about a minute.
const LEASE_STALL: Duration = Duration::from_secs(120);
const POLL_STALL: Duration = Duration::from_secs(180);
/// The watchdog starts judging this long after start, then every 15 seconds.
const WATCHDOG_GRACE: Duration = Duration::from_secs(120);
const WATCHDOG_EVERY: Duration = Duration::from_secs(15);
/// One scheduler reconciliation round.
const SCHEDULE_TIMEOUT: Duration = Duration::from_secs(600);
/// How far a loop's heartbeat threshold stays above the time limit on one
/// item it runs (see `stall_threshold`).
const STALL_MARGIN: Duration = Duration::from_secs(60);
/// Attempts at one inbox update before it is failed.
const UPDATE_ATTEMPTS: i64 = 3;
/// Shutdown: how long the loops get to finish their round, after a signal and
/// after the watchdog (or a supervisor that gave up) stopped the service.
const SIGNAL_GRACE: Duration = Duration::from_secs(50);
const WATCHDOG_STOP_GRACE: Duration = Duration::from_secs(20);

#[derive(Clone)]
struct Health {
    db: Database,
    tenant: String,
    mode: Mode,
    watch: Arc<Watch>,
    limits: Limits,
}
async fn health() -> Json<Value> {
    Json(json!({"status":"alive","version":env!("CARGO_PKG_VERSION")}))
}
async fn ready(State(state): State<Health>) -> (StatusCode, Json<Value>) {
    let readiness = supervisor::readiness(
        &state.db,
        &state.tenant,
        state.mode,
        &state.watch,
        &state.limits,
    )
    .await;
    (
        if readiness.ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(readiness.body),
    )
}
/// Time limits on one inbox update and on one job (R73): past them the work
/// counts as failed (see `handle_update` and `contain_job`). A job's limit
/// stays under its claim (JOB_LEASE_SECONDS), so a job running in a task of
/// its own ends before the runner can take it back and start it again.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub update_timeout: Duration,
    pub job_timeout: Duration,
}
impl Default for Pace {
    fn default() -> Self {
        Self {
            update_timeout: Duration::from_secs(180),
            job_timeout: Duration::from_secs(100),
        }
    }
}
/// A loop's heartbeat threshold (R73): the configured one, but at least a
/// minute over the time limit on one item the loop runs, so a slow update or
/// job is ended by its own limit (and counted against its retries) before
/// the supervisor aborts the whole loop.
pub fn stall_threshold(configured: Duration, item_limit: Duration) -> Duration {
    configured.max(item_limit + STALL_MARGIN)
}
/// Job kinds that wait on outside services for seconds: each runs in its own
/// task (see `jobs`) instead of a chat's lane, where it would hold up that
/// lane's sends. `ai_probe` is /ai's 測試連線, up to 20 seconds (09-29);
/// `ai_chat` an AI 助手 answer or fortune, up to about 70 (a model call's
/// turn, 20, and a streamed answer, 45); `nsfw_check` a 色情檢測 look, up to
/// about 85 (nsfw::LONGEST_WAIT: a rating's turn, 25, the download, 20,
/// preparing, 10, and the rating, 30, since 09-30); `verify_judge` the AI judging a 智慧
/// verification answer, up to about 5 (the review models race, each within
/// 5). `group_ad` (群內廣告) stays in its group's lane: two quick reads, and
/// the lane keeps one group's ad jobs from racing each other.
pub fn off_lane(kind: &str) -> bool {
    matches!(
        kind,
        "ai_review" | "query" | "ai_probe" | "ai_chat" | "nsfw_check" | "verify_judge"
    )
}
pub async fn serve(config: Config) -> Result<()> {
    let db = Database::connect(&config.database_url).await?;
    db.migrate().await?;
    let cancel = CancellationToken::new();
    let limits = config.watchdog;
    let watch = Arc::new(Watch::new(Some(db.clone()), &config.tenant_id));
    let state = Health {
        db: db.clone(),
        tenant: config.tenant_id.clone(),
        mode: config.mode,
        watch: watch.clone(),
        limits,
    };
    // Each process start, for counting restarts per day (R74).
    supervisor::record_event(
        &db,
        &config.tenant_id,
        "runtime_start",
        "serve",
        if config.mode == Mode::Polling {
            "polling"
        } else {
            "standby"
        },
        0,
    )
    .await;
    let router = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(address=%listener.local_addr()?,"health server listening");
    let stop = cancel.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
    });
    let mut tasks = vec![];
    // The bot lease this process holds (name, owner): released at the end.
    let mut held = None;
    if config.mode == Mode::Polling {
        let api = Arc::new(Telegram::new(
            &config.telegram_api,
            config.bot_token.as_deref().context("BOT_TOKEN required")?,
        )?);
        let identity = api.identity().await?;
        let webhook = api.call("getWebhookInfo", json!({})).await?;
        if webhook["url"].as_str().is_some_and(|s| !s.is_empty()) {
            bail!("existing webhook detected; polling refused to preserve existing bot deployment");
        }
        let bot_id = identity["id"].as_i64().context("invalid bot identity")?;
        crate::ingress::bind_bot(&db, &config.tenant_id, bot_id).await?;
        let owner = uuid::Uuid::new_v4().to_string();
        let lease_name = format!("telegram:{bot_id}");
        if !db.acquire_lease(&lease_name, &owner, now(), 90).await? {
            bail!("another process holds this bot lease");
        }
        let scoped: Arc<dyn crate::bot::api::BotApi> = Arc::new(ScopedApi::new(
            api,
            db.clone(),
            config.tenant_id.clone(),
            config.access.clone(),
        ));
        // 網頁後台 (10-20; 10-21 通知抽屜): with the page on, what reaches
        // someone's private chat while they are on the page is also kept for
        // its notification drawer.
        let scoped: Arc<dyn crate::bot::api::BotApi> =
            if crate::dashboard::serves(&config.tenant_id) {
                Arc::new(crate::dashboard::mirror::MirrorApi::new(scoped))
            } else {
                scoped
            };
        let engine = Engine {
            db: db.clone(),
            api: scoped,
            tenant: config.tenant_id.clone(),
            bot_id,
            username: identity["username"].as_str().unwrap_or("").into(),
            access: config.access.clone(),
            identity: config.identity.clone(),
            gate: Arc::default(),
            lookups: Arc::default(),
            ai: config.ai.clone(),
        };
        tracing::info!(bot_id,tenant=%config.tenant_id,"polling enabled");
        // Card backgrounds and fonts ready before the first card.
        tokio::task::spawn_blocking(crate::content::card::warm_up);
        // 授權名單 (10-10): the bot's own list, started once from what its
        // owners had listed group by group. Before the first update is
        // taken, so nobody listed is refused meanwhile; a failure is tried
        // again at the next start, the bot starts anyway.
        match crate::bot::operators::seed(&db, &config.tenant_id).await {
            Ok(0) => {}
            Ok(taken) => tracing::info!(taken, "authorized list started from the groups' lists"),
            Err(error) => tracing::error!(error=%error, "authorized list not started"),
        }
        // 逐顆按鈕顏色 (10-20): the owners' choices, before the first send;
        // unreadable, every button keeps the deployment's color.
        match crate::bot::style::load(&db, &config.tenant_id, bot_id).await {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "button colors loaded"),
            Err(error) => tracing::error!(error=%error, "button colors not loaded"),
        }
        // Each one's own commands (/ads, /ai…) in their command menu; best
        // effort.
        let menu_engine = engine.clone();
        tokio::spawn(async move {
            crate::bot::groupcmds::register_default_commands(&menu_engine).await;
            crate::bot::ads::register_owner_commands(&menu_engine).await;
        });
        // Paid cloning set up wrong turns itself off; the bot starts anyway.
        // In force: app.env's settings with the owners' /trc20 ones (09-30).
        match crate::payments::trc20::effective(&db, &config.tenant_id).await {
            Ok(Some(Ok(trc20))) => {
                match crate::payments::trc20::sync_products(&db, &config.tenant_id, &trc20).await {
                    Ok(()) => tracing::info!(prices=?trc20.prices, "paid cloning enabled"),
                    Err(error) => tracing::error!(error=%error, "paid cloning products rejected"),
                }
            }
            Ok(Some(Err(error))) => {
                tracing::error!(error=%error, "paid cloning settings rejected; paid cloning disabled")
            }
            Ok(None) => {}
            Err(error) => tracing::error!(error=%error, "paid cloning settings unreadable"),
        }
        // Work enqueues sends; the job runner picks them up at once and runs
        // different chats side by side, so one chat's sends never queue behind
        // another's or behind inbox processing. WebApp's answers wake it too.
        let jobs_wake = Arc::new(tokio::sync::Notify::new());
        // 入群驗證 WebApp (步驟 9): its page on its own host-local port, like
        // the health server outside the supervisor. Set up wrong, or the port
        // taken, the mode stays locked and newcomers get a sum; the bot
        // starts anyway.
        if let Some(site) = webapp::global() {
            match tokio::net::TcpListener::bind(site.bind).await {
                Ok(listener) => {
                    tracing::info!(address=?listener.local_addr().ok(), public=%site.public_url, "WebApp verification listening");
                    webapp::set_ready(true);
                    let (router, stop) = (
                        webapp::router(engine.clone(), jobs_wake.clone()),
                        cancel.clone(),
                    );
                    // Answers in flight get `STOP_GRACE` to finish; a
                    // connection held open past it (a slow sender) does
                    // not keep the service, and its lease, from stopping.
                    tasks.push(tokio::spawn(async move {
                        let served = axum::serve(listener, router)
                            .with_graceful_shutdown(stop.clone().cancelled_owned());
                        tokio::select! {
                            served = served.into_future() => if let Err(error) = served {
                                tracing::error!(error=%error, "WebApp verification server stopped");
                            },
                            _ = async {
                                stop.cancelled().await;
                                tokio::time::sleep(webapp::STOP_GRACE).await;
                            } => tracing::warn!("WebApp verification server did not stop in time"),
                        }
                        webapp::set_ready(false);
                    }));
                }
                Err(error) => {
                    tracing::error!(error=%error, address=%site.bind, "WebApp verification port not taken; the mode stays locked");
                }
            }
        }
        // 網頁後台 (10-20): its page on its own host-local port, behind the
        // public address's reverse proxy, like the WebApp's. Set up wrong,
        // or the port taken, there is no page and /web says so; the bot
        // starts anyway.
        if let Some(site) = crate::dashboard::global().filter(|c| c.tenant == config.tenant_id) {
            match tokio::net::TcpListener::bind(site.bind).await {
                Ok(listener) => {
                    tracing::info!(address=?listener.local_addr().ok(), public=%site.public_url, "dashboard listening");
                    crate::dashboard::set_ready(true);
                    let (router, stop) = (
                        crate::dashboard::router(engine.clone(), jobs_wake.clone(), site.clone()),
                        cancel.clone(),
                    );
                    tasks.push(tokio::spawn(async move {
                        let served = axum::serve(listener, router)
                            .with_graceful_shutdown(stop.clone().cancelled_owned());
                        tokio::select! {
                            served = served.into_future() => if let Err(error) = served {
                                tracing::error!(error=%error, "dashboard server stopped");
                            },
                            _ = async {
                                stop.cancelled().await;
                                tokio::time::sleep(crate::dashboard::STOP_GRACE).await;
                            } => tracing::warn!("dashboard server did not stop in time"),
                        }
                        crate::dashboard::set_ready(false);
                    }));
                }
                Err(error) => {
                    tracing::error!(error=%error, address=%site.bind, "dashboard port not taken; no dashboard");
                }
            }
        }
        // 防洪排隊 (10-01): the flood queue and the send pacer are on in the
        // service.
        crate::floodgate::enable();
        crate::floodgate::pacer::enable();
        let give_up = !limits.exit_after.is_zero();
        tasks.extend(
            spawn_loops(
                engine.clone(),
                watch.clone(),
                cancel.clone(),
                limits,
                give_up,
                (lease_name.clone(), owner.clone()),
                jobs_wake,
                true,
            )
            .tasks,
        );
        // The buyers' own bots (A3 part 2, 10-06) run beside this one. Their
        // manager has a watch of its own: whatever happens to a clone, or a
        // manager that fails and is restarted, never counts against this
        // bot's readiness. Only a manager stuck where it cannot be stopped
        // stops the service, as any loop would (`supervise`).
        {
            let (hosted, stop) = (crate::clonerun::Hosted::default(), cancel.clone());
            tasks.push(supervise(
                "clones",
                Policy::new(crate::clonerun::STALL, false),
                Arc::new(Watch::new(Some(db.clone()), &config.tenant_id)),
                cancel.clone(),
                move |beat| {
                    crate::clonerun::run(engine.clone(), limits, hosted.clone(), beat, stop.clone())
                },
            ));
        }
        if supervisor::last_resort(watch.clone()).is_err() {
            tracing::warn!("last-resort watchdog thread not started");
        }
        held = Some((lease_name, owner));
    } else {
        tracing::info!("standby mode: no Telegram polling or outgoing actions");
    }
    // Why the service stops on its own: the watchdog's reason, or the
    // supervisor's when it gave up; none for a signal, a lost lease or a
    // refused credential.
    let polling = config.mode == Mode::Polling;
    let stopped: Option<String> = tokio::select! {
        _ = shutdown_signal() => None,
        _ = cancel.cancelled() => watch.fatal(),
        reason = watchdog(state), if polling => Some(reason),
    };
    cancel.cancel();
    let grace = if stopped.is_some() {
        WATCHDOG_STOP_GRACE
    } else {
        SIGNAL_GRACE
    };
    let finished = tokio::time::timeout(grace, futures_util::future::join_all(tasks))
        .await
        .is_ok();
    if !finished {
        tracing::warn!("background loops did not stop in time");
    }
    // Give the lease up so the next process need not wait for it to expire;
    // only when the loops have stopped, or the process exits right after.
    if let Some((name, owner)) = &held
        && (finished || stopped.is_some())
        && !matches!(
            tokio::time::timeout(Duration::from_secs(5), db.release_lease(name, owner)).await,
            Ok(Ok(()))
        )
    {
        tracing::warn!("bot lease not released; it expires on its own");
    }
    match tokio::time::timeout(Duration::from_secs(5), server).await {
        Ok(served) => served??,
        Err(_) => tracing::warn!("health server did not stop in time"),
    }
    if tokio::time::timeout(Duration::from_secs(5), db.pool.close())
        .await
        .is_err()
    {
        tracing::warn!("database connections did not close in time");
    }
    match stopped {
        Some(reason) => Err(anyhow!("watchdog restart: {reason}")),
        None => Ok(()),
    }
}
/// One bot's loops, running: what `spawn_loops` hands back.
pub(crate) struct Loops {
    pub tasks: Vec<tokio::task::JoinHandle<()>>,
    /// The code Telegram refused the polling with when the loops stopped
    /// themselves for it: 401 (the token), 409 (polled elsewhere); else 0.
    pub refused: Arc<AtomicI64>,
}
/// Start one bot's loops under supervision (R73; six of them since 防洪排隊
/// added its own, 10-01): one that panics or stops showing progress is
/// restarted; with `give_up`, one that keeps failing stops the service for
/// its container to restart. `lease` is the bot lease (name, owner) the
/// caller already holds. `main`: the deployment's own bot, which alone
/// settles paid cloning; a clone (A3 part 2) runs the same loops as its own
/// tenant, and `cancel` stops just that bot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_loops(
    engine: Engine,
    watch: Arc<Watch>,
    cancel: CancellationToken,
    limits: Limits,
    give_up: bool,
    lease: (String, String),
    jobs_wake: Arc<tokio::sync::Notify>,
    main: bool,
) -> Loops {
    let db = engine.db.clone();
    let (lease_name, owner) = lease;
    let mut tasks = vec![];
    let refused = Arc::new(AtomicI64::new(0));
    let pace = Pace::default();
    // Kept outside the lease loop, so a restarted loop still knows when
    // the lease was last renewed.
    let renewed = Arc::new(AtomicI64::new(now()));
    {
        let (db, name, owner, renewed, stop) = (
            db.clone(),
            lease_name.clone(),
            owner.clone(),
            renewed.clone(),
            cancel.clone(),
        );
        tasks.push(supervise(
            "lease",
            Policy::new(LEASE_STALL, give_up),
            watch.clone(),
            cancel.clone(),
            move |beat| {
                keep_lease(
                    db.clone(),
                    name.clone(),
                    owner.clone(),
                    renewed.clone(),
                    beat,
                    stop.clone(),
                )
            },
        ));
    }
    // Poll wakes work as soon as a batch lands, instead of work discovering it on
    // its next periodic scan.
    let wake = Arc::new(tokio::sync::Notify::new());
    {
        let (engine, polled, wake, refused, stop) = (
            engine.clone(),
            watch.polled.clone(),
            wake.clone(),
            refused.clone(),
            cancel.clone(),
        );
        tasks.push(supervise(
            "poll",
            Policy::new(POLL_STALL, give_up),
            watch.clone(),
            cancel.clone(),
            move |beat| {
                poll(
                    engine.clone(),
                    beat,
                    polled.clone(),
                    wake.clone(),
                    refused.clone(),
                    stop.clone(),
                )
            },
        ));
    }
    {
        let (engine, wake, jobs_wake, stop) = (
            engine.clone(),
            wake.clone(),
            jobs_wake.clone(),
            cancel.clone(),
        );
        tasks.push(supervise(
            "work",
            Policy::new(stall_threshold(limits.stall, pace.update_timeout), give_up),
            watch.clone(),
            cancel.clone(),
            move |beat| {
                work(
                    engine.clone(),
                    wake.clone(),
                    jobs_wake.clone(),
                    beat,
                    stop.clone(),
                )
            },
        ));
    }
    {
        let (engine, jobs_wake, stop) = (engine.clone(), jobs_wake.clone(), cancel.clone());
        tasks.push(supervise(
            "jobs",
            Policy::new(stall_threshold(limits.stall, pace.job_timeout), give_up),
            watch.clone(),
            cancel.clone(),
            move |beat| jobs(engine.clone(), jobs_wake.clone(), beat, stop.clone()),
        ));
    }
    {
        let (engine, stop) = (engine.clone(), cancel.clone());
        tasks.push(supervise(
            "floodgate",
            Policy::new(
                stall_threshold(limits.stall, Duration::from_secs(60)),
                give_up,
            ),
            watch.clone(),
            cancel.clone(),
            move |beat| crate::floodgate::worker::run(engine.clone(), beat, stop.clone()),
        ));
    }
    {
        let stop = cancel.clone();
        tasks.push(supervise(
            "scheduler",
            Policy::new(stall_threshold(limits.stall * 3, SCHEDULE_TIMEOUT), give_up),
            watch,
            cancel,
            move |beat| scheduler(engine.clone(), main, beat, stop.clone()),
        ));
    }
    Loops { tasks, refused }
}
/// Polling mode: two minutes after start, judge readiness every 15 seconds and
/// record its changes (runtime_unready, runtime_ready). Returns why the
/// process should restart once a restartable failure has lasted
/// GOUER_WATCHDOG_EXIT_SECONDS; with that at zero it only records.
async fn watchdog(state: Health) -> String {
    tokio::time::sleep(WATCHDOG_GRACE).await;
    let exit_after = state.limits.exit_after.as_secs() as i64;
    let mut clock = WatchdogState::default();
    let mut ready = true;
    loop {
        let readiness = supervisor::readiness(
            &state.db,
            &state.tenant,
            state.mode,
            &state.watch,
            &state.limits,
        )
        .await;
        let reasons = readiness.reasons.join("; ");
        if readiness.ready != ready {
            ready = readiness.ready;
            if ready {
                tracing::info!("service ready again");
            } else {
                tracing::warn!(reasons = %reasons, "service not ready");
            }
            state
                .watch
                .record(
                    if ready {
                        "runtime_ready"
                    } else {
                        "runtime_unready"
                    },
                    "readiness",
                    &reasons,
                )
                .await;
        }
        if let Some(reason) = clock.step(
            readiness.ready,
            readiness.restartable_failure,
            now(),
            exit_after,
        ) {
            let reason = format!("{reason}: {reasons}");
            tracing::error!(reason = %reason, "lasting failure; stopping the service for a restart");
            state
                .watch
                .record("runtime_exit", "watchdog", &reason)
                .await;
            return reason;
        }
        tokio::time::sleep(WATCHDOG_EVERY).await;
    }
}
/// `gouer probe`, the container health check: readiness (/readyz) in polling
/// mode; liveness (/healthz) in standby, which is never ready by design. Four
/// seconds at most.
pub async fn probe(config: &Config) -> Result<bool> {
    let mut address = config.bind;
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let route = if config.mode == Mode::Polling {
        "readyz"
    } else {
        "healthz"
    };
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()?
        .get(format!("http://{address}/{route}"))
        .send()
        .await?;
    Ok(response.status().is_success())
}
/// Keep the bot lease: renew every 20 seconds. A database error is retried
/// every 5 seconds and only given up 60 seconds after the last renewal (the
/// lease lasts 90); another process holding it stops the service at once.
async fn keep_lease(
    db: Database,
    name: String,
    owner: String,
    renewed: Arc<AtomicI64>,
    beat: Beat,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(20)) => {}
        }
        loop {
            beat.touch();
            let result = db.acquire_lease(&name, &owner, now(), 90).await;
            match supervisor::lease_verdict(&result, now() - renewed.load(Ordering::Relaxed)) {
                supervisor::LeaseVerdict::Renewed => {
                    renewed.store(now(), Ordering::Relaxed);
                    break;
                }
                supervisor::LeaseVerdict::Retry => {
                    tracing::warn!("bot lease renewal failed; retrying");
                    tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    }
                }
                supervisor::LeaseVerdict::Lost => {
                    tracing::error!("bot lease lost");
                    cancel.cancel();
                    return;
                }
            }
        }
    }
}
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("signal handler");
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=terminate.recv()=>{}}
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
/// Fetch updates into the inbox. `alive` is this loop's heartbeat (every
/// round); `polled` marks a successful fetch, for readiness.
async fn poll(
    engine: Engine,
    alive: Beat,
    polled: Beat,
    wake: Arc<tokio::sync::Notify>,
    refused: Arc<AtomicI64>,
    cancel: CancellationToken,
) {
    while !cancel.is_cancelled() {
        alive.touch();
        let result:Result<()>=async{
            let offset=crate::ingress::offset(&engine.db,&engine.tenant).await?;
            let updates=engine.api.call("getUpdates",json!({"offset":offset,"timeout":25,"allowed_updates":["message","edited_message","channel_post","edited_channel_post","callback_query","chat_join_request","chat_member","my_chat_member","inline_query","pre_checkout_query","message_reaction"]})).await?;
            let stored=crate::ingress::store_batch(&engine.db,&engine.tenant,&updates,now_millis(),Some(&engine.access)).await?;
            polled.touch();
            // 訪客機器人補刪 (10-06): what members sent before now is in the inbox.
            engine.lookups.guests.read(now_millis());
            if stored>0{wake.notify_one();}
            Ok(())
        }.await;
        if let Err(error) = result {
            if let Some(ApiError::Rejected {
                code: code @ (401 | 409),
                ..
            }) = error.downcast_ref::<ApiError>()
            {
                refused.store(*code, Ordering::Relaxed);
                tracing::error!(tenant=%engine.tenant, "polling stopped: invalid credential or competing bot process");
                cancel.cancel();
                break;
            }
            tracing::warn!("polling failed; retrying without advancing durable offset");
            tokio::select! {_=cancel.cancelled()=>break,_=tokio::time::sleep(std::time::Duration::from_secs(5))=>{}}
        }
    }
}
async fn work(
    engine: Engine,
    wake: Arc<tokio::sync::Notify>,
    jobs_wake: Arc<tokio::sync::Notify>,
    beat: Beat,
    cancel: CancellationToken,
) {
    let pace = Pace::default();
    while !cancel.is_cancelled() {
        beat.touch();
        // A full page, or one that left some of a busy chat's updates for the
        // next (10-01), means more are waiting; skip the idle wait then.
        let drained = match process_page(&engine, &jobs_wake, &cancel, &beat, &pace).await {
            Ok((count, more)) => count < 50 && !more,
            Err(_) => {
                tracing::error!("cannot read inbox");
                true
            }
        };
        // Anything processed above has its sends enqueued by now.
        jobs_wake.notify_one();
        if !drained {
            continue;
        }
        // Wake immediately when poll stores a batch; the timer is only a fallback
        // for a wake that raced ahead of this wait (Notify keeps one permit).
        tokio::select! {
            _=cancel.cancelled()=>break,
            _=wake.notified()=>{},
            _=tokio::time::sleep(std::time::Duration::from_millis(350))=>{},
        }
    }
}
/// The chat an update belongs to: its lane in `process_pending`. Private chats
/// are keyed by the user, so one person's clicks and replies stay in order.
pub fn lane_of(update: &crate::model::Update) -> i64 {
    if let Some(callback) = &update.callback_query {
        return callback
            .message
            .as_ref()
            .map_or(callback.from.id, |m| m.chat.id);
    }
    if let Some(message) = update.message() {
        return message.chat.id;
    }
    for key in [
        "chat_member",
        "my_chat_member",
        "chat_join_request",
        "message_reaction",
    ] {
        if let Some(chat) = update.extra.get(key).and_then(|v| v["chat"]["id"].as_i64()) {
            return chat;
        }
    }
    for key in ["inline_query", "pre_checkout_query"] {
        if let Some(user) = update.extra.get(key).and_then(|v| v["from"]["id"].as_i64()) {
            return user;
        }
    }
    0
}
/// Handle one inbox page with one lane per chat: a group's updates keep their
/// order, while different groups and private chats no longer wait for each
/// other. Returns how many updates the page held.
pub async fn process_pending(
    engine: &Engine,
    jobs_wake: &tokio::sync::Notify,
    cancel: &CancellationToken,
) -> Result<usize> {
    process_pending_with(
        engine,
        jobs_wake,
        cancel,
        &Beat::default(),
        &Pace::default(),
    )
    .await
}
/// `process_pending` with the work loop's heartbeat, touched after each
/// update, and the time limit on one update (R73).
pub async fn process_pending_with(
    engine: &Engine,
    jobs_wake: &tokio::sync::Notify,
    cancel: &CancellationToken,
    beat: &Beat,
    pace: &Pace,
) -> Result<usize> {
    Ok(process_page(engine, jobs_wake, cancel, beat, pace).await?.0)
}
/// `process_pending_with`, and whether more updates were pending than the
/// page took (`Database::pending_page`).
async fn process_page(
    engine: &Engine,
    jobs_wake: &tokio::sync::Notify,
    cancel: &CancellationToken,
    beat: &Beat,
    pace: &Pace,
) -> Result<(usize, bool)> {
    let (updates, more) = engine.db.pending_page(&engine.tenant).await?;
    let count = updates.len();
    let mut lanes: std::collections::BTreeMap<i64, Vec<(i64, crate::model::Update)>> =
        Default::default();
    for (received_ms, update) in updates {
        lanes
            .entry(lane_of(&update))
            .or_default()
            .push((received_ms, update));
    }
    futures_util::future::join_all(lanes.into_values().map(|lane| async move {
        let run = async move {
            for (received_ms, update) in lane {
                if cancel.is_cancelled() {
                    break;
                }
                handle_update(engine, update, received_ms, jobs_wake, pace).await;
                beat.touch();
            }
        };
        // A panic outside the update handler (its bookkeeping) ends only this
        // lane's round; its updates stay pending for the next page.
        if let Err(panic) = AssertUnwindSafe(run).catch_unwind().await {
            tracing::error!(panic = %supervisor::panic_message(&*panic), "inbox lane panicked; its updates stay pending");
        }
    }))
    .await;
    Ok((count, more))
}
/// Process one update within `pace.update_timeout`, a panic turned into an
/// ordinary failure (R73): both go through the bounded retry.
async fn process_contained(
    engine: &Engine,
    update: &crate::model::Update,
    pace: &Pace,
) -> Result<()> {
    let processed = AssertUnwindSafe(engine.process(update, now())).catch_unwind();
    match tokio::time::timeout(pace.update_timeout, processed).await {
        Ok(Ok(result)) => result,
        Ok(Err(panic)) => {
            let message = supervisor::panic_message(&*panic);
            tracing::error!(update_id = update.update_id, panic = %message, "update handler panicked");
            supervisor::record_event(
                &engine.db,
                &engine.tenant,
                "runtime_panic",
                "update",
                &message,
                0,
            )
            .await;
            // Without the panic's text, which may be Chinese and would then
            // be shown to the user as an answer (see editor::error_text)
            // instead of going through the bounded retry.
            Err(anyhow!("update handler panicked"))
        }
        Err(_) => {
            tracing::error!(update_id = update.update_id, "update handling timed out");
            supervisor::record_event(
                &engine.db,
                &engine.tenant,
                "runtime_stall",
                "update",
                &format!(
                    "update {} ran past {}s",
                    update.update_id,
                    pace.update_timeout.as_secs()
                ),
                0,
            )
            .await;
            Err(anyhow!("update handling timed out"))
        }
    }
}
/// Clicks and messages in a private chat: their answer is one person's screen.
fn private_update(update: &crate::model::Update) -> bool {
    if let Some(callback) = &update.callback_query {
        return callback
            .message
            .as_ref()
            .is_some_and(|m| m.chat.kind == "private" && m.chat.id == callback.from.id);
    }
    update
        .message
        .as_ref()
        .is_some_and(|m| m.chat.kind == "private")
}
/// The id prefix of card photos this update may have queued: a group message
/// that is a single @mention, or the private card preview button.
fn card_jobs(tenant: &str, update: &crate::model::Update) -> Option<String> {
    if let Some(callback) = &update.callback_query {
        let chat = callback
            .data
            .strip_prefix("cardp:")?
            .split(':')
            .next()?
            .parse::<i64>()
            .ok()?;
        return Some(format!("{tenant}:cardpreview:{chat}:{}:", callback.from.id));
    }
    let message = update.message.as_ref()?;
    (message.chat.is_group() && crate::bot::cards::mention_target(message).is_some())
        .then(|| format!("{tenant}:card:{}:", message.chat.id))
}
/// Handle one inbox update: scope check, early acknowledgement, processing
/// (time-limited, panics contained), timing log, and bounded retry or user
/// feedback on failure.
async fn handle_update(
    engine: &Engine,
    update: crate::model::Update,
    received_ms: i64,
    jobs_wake: &tokio::sync::Notify,
    pace: &Pace,
) {
    if !engine
        .access
        .update(&serde_json::to_value(&update).unwrap_or(Value::Null))
    {
        let _ = sqlx::query(&engine.db.sql("UPDATE inbox SET state='quarantined' WHERE tenant=? AND update_id=? AND state='pending'"))
                .bind(&engine.tenant).bind(update.update_id).execute(&engine.db.pool).await;
        return;
    }
    // 訪客機器人補刪 (10-06): noted even if the update is then given up.
    crate::moderation::guest::seen(engine, &update);
    let started = std::time::Instant::now();
    let queued_ms = now_millis().saturating_sub(received_ms);
    // Acknowledge a private-menu click right away, alongside handling:
    // the spinner clears after one round trip instead of after the
    // permission check, and the handler's own plain answer is dropped
    // (see ui::present). Failure here only costs the spinner.
    let early = update
        .callback_query
        .as_ref()
        .filter(|cb| crate::bot::ui::early_ack(cb));
    // Spawned rather than joined: the response must be enqueued and the
    // job runner woken as soon as handling finishes, not when the
    // acknowledgement round trip happens to complete.
    if let Some(cb) = early {
        let engine = engine.clone();
        let raw = serde_json::to_value(&update).unwrap_or(Value::Null);
        let id = cb.id.clone();
        let update_id = update.update_id;
        tokio::spawn(async move {
            if engine
                .access
                .permit_callback(&engine.db, &engine.tenant, &raw, received_ms / 1000)
                .await
                .is_err()
            {
                return;
            }
            if engine
                .api
                .call("answerCallbackQuery", json!({"callback_query_id":id}))
                .await
                .is_err()
            {
                tracing::warn!(update_id, "early callback acknowledgement failed");
            }
        });
    }
    // Counted before it runs (R73): an update that takes the work loop or
    // the whole process down with it (stuck outside an await point, or past
    // the loop's stall threshold) still uses up its attempts, instead of
    // coming back first on every restart.
    if !begin_attempt(engine, update.update_id).await {
        tracing::warn!(
            update_id = update.update_id,
            "update given up: its earlier attempts never finished"
        );
        give_up_update(engine, &update, early.is_some()).await;
        return;
    }
    let result = process_contained(engine, &update, pace).await;
    let handled_ms = started.elapsed().as_millis() as u64;
    // Private fast path (D7): send this update's first ready jobs from this lane
    // right away instead of waiting for the job runner to claim them; chained
    // jobs (the removal of a typed input after the new screen) follow as usual.
    if result.is_ok() && private_update(&update) {
        match engine
            .db
            .claim_update_jobs(&engine.tenant, update.update_id, now())
            .await
        {
            Ok(jobs) if !jobs.is_empty() => execute_lane(engine, jobs).await,
            Ok(_) => {}
            Err(_) => tracing::warn!("fast path claim failed; the job runner will send"),
        }
    }
    // Card fast path: a card photo queued by this update is sent at once, in
    // its own task so this lane goes on, instead of waiting for the job
    // runner's next round behind other chats' sends.
    if result.is_ok()
        && let Some(prefix) = card_jobs(&engine.tenant, &update)
    {
        match engine
            .db
            .claim_prefixed_jobs(&engine.tenant, &prefix, now())
            .await
        {
            Ok(jobs) if !jobs.is_empty() => {
                let engine = engine.clone();
                tokio::spawn(async move { execute_lane(&engine, jobs).await });
            }
            Ok(_) => {}
            Err(_) => tracing::warn!("card fast path claim failed; the job runner will send"),
        }
    }
    // Wake the job runner now; the rest of this batch continues meanwhile.
    jobs_wake.notify_one();
    // Timing evidence for latency work: how long the update sat in the
    // inbox before pickup, and how long handling took. In a burst the lines
    // are counted and summarized instead (`lograte`).
    // Pickup to the end of the fast-path send: this server's share of a click.
    let answered_ms = started.elapsed().as_millis() as u64;
    if crate::lograte::note("update processed", answered_ms, result.is_ok()) {
        tracing::info!(
            update_id = update.update_id,
            queued_ms,
            handled_ms,
            answered_ms,
            ok = result.is_ok(),
            "update processed"
        );
    }
    match result {
        Ok(()) => {}
        Err(error) => {
            let actor = update
                .callback_query
                .as_ref()
                .map(|c| c.from.id)
                .or_else(|| update.message().and_then(|m| m.from.as_ref()).map(|u| u.id));
            if let Some(actor) = actor {
                let (language, _) = engine
                    .db
                    .preferences(&engine.tenant, actor)
                    .await
                    .unwrap_or_default();
                if let Some(text) = crate::bot::editor::error_text(&error, &language) {
                    let effects = if let Some(cb) = &update.callback_query {
                        if early.is_some() {
                            // Already acknowledged: the alert channel is used up.
                            vec![hint(cb.from.id, &text)]
                        } else {
                            vec![Effect::new(
                                "answerCallbackQuery",
                                json!({"callback_query_id":cb.id,"text":text,"show_alert":true}),
                            )]
                        }
                    } else if update.message().is_some_and(|m| m.chat.kind == "private") {
                        vec![hint(actor, &text)]
                    } else {
                        vec![]
                    };
                    if engine
                        .db
                        .complete_update(&engine.tenant, update.update_id, &effects)
                        .await
                        .is_ok()
                    {
                        return;
                    }
                }
            }
            tracing::warn!(
                update_id = update.update_id,
                "update processing failed; retained for bounded retry"
            );
            // This attempt was counted when it began.
            let attempts: Result<i64, sqlx::Error> = sqlx::query_scalar(
                &engine
                    .db
                    .sql("SELECT attempts FROM inbox WHERE tenant=? AND update_id=?"),
            )
            .bind(&engine.tenant)
            .bind(update.update_id)
            .fetch_one(&engine.db.pool)
            .await;
            if attempts.unwrap_or(0) >= UPDATE_ATTEMPTS {
                give_up_update(engine, &update, early.is_some()).await;
            }
        }
    }
}
/// Count one attempt at an inbox update before it runs; false when its
/// attempts are used up already. A database error lets it run (the count
/// is then unknown, as the outcome is likely to be).
async fn begin_attempt(engine: &Engine, update: i64) -> bool {
    sqlx::query(
        &engine.db.sql(
            "UPDATE inbox SET attempts=attempts+1 WHERE tenant=? AND update_id=? AND attempts<?",
        ),
    )
    .bind(&engine.tenant)
    .bind(update)
    .bind(UPDATE_ATTEMPTS)
    .execute(&engine.db.pool)
    .await
    .map_or(true, |done| done.rows_affected() == 1)
}
/// An update out of attempts: failed, with a private "not completed" hint to
/// the person in their language (an alert for a click not acknowledged yet).
async fn give_up_update(engine: &Engine, update: &crate::model::Update, acknowledged: bool) {
    let actor = update
        .callback_query
        .as_ref()
        .map(|c| c.from.id)
        .or_else(|| update.message().and_then(|m| m.from.as_ref()).map(|u| u.id));
    let language = match actor {
        Some(actor) => engine
            .db
            .preferences(&engine.tenant, actor)
            .await
            .map(|(language, _)| language)
            .unwrap_or_else(|_| crate::bot::lang::default_language()),
        None => crate::bot::lang::default_language(),
    };
    let effects = if let Some(cb) = &update.callback_query {
        let text = crate::bot::lang::choose(
            &language,
            "操作未完成。請確認權限與設定，並重新開啟選單。",
            "操作未完成。请确认权限与设置，并重新打开菜单。",
            "The action was not completed. Check permissions and settings, then reopen the menu.",
        );
        if acknowledged {
            vec![hint(cb.from.id, text)]
        } else {
            vec![Effect::new(
                "answerCallbackQuery",
                json!({"callback_query_id":cb.id,"text":text,"show_alert":true}),
            )]
        }
    } else if let Some(m) = update.message() {
        if m.chat.kind == "private" {
            vec![hint(
                m.chat.id,
                crate::bot::lang::choose(
                    &language,
                    "操作未完成。請檢查輸入，或使用 /cancel 取消後重試。",
                    "操作未完成。请检查输入，或使用 /cancel 取消后重试。",
                    "The action was not completed. Check your input, or send /cancel and try again.",
                ),
            )]
        } else {
            vec![]
        }
    } else {
        vec![]
    };
    let _ = engine
        .db
        .complete_update(&engine.tenant, update.update_id, &effects)
        .await;
    let _ = sqlx::query(
        &engine
            .db
            .sql("UPDATE inbox SET state='failed' WHERE tenant=? AND update_id=?"),
    )
    .bind(&engine.tenant)
    .bind(update.update_id)
    .execute(&engine.db.pool)
    .await;
}
/// Claim due jobs in batches and run them with one lane per chat: sends to the
/// same chat keep their claim order, different chats (and the chat-less callback
/// acknowledgements) go out side by side. Dependencies are enforced by
/// `claim_job`, which only hands out jobs whose parent is done, so a chain simply
/// continues on the next batch.
async fn jobs(
    engine: Engine,
    wake: Arc<tokio::sync::Notify>,
    beat: Beat,
    cancel: CancellationToken,
) {
    // Large enough that a burst of deletions in one group is claimed together
    // and sent as one request (see `execute_lane`).
    const BATCH: usize = 32;
    let pace = Pace::default();
    while !cancel.is_cancelled() {
        beat.touch();
        let mut lanes: std::collections::BTreeMap<(i64, i64), Vec<Job>> = Default::default();
        // The round's jobs claimed at once (10-01).
        let round = match engine.db.claim_jobs(&engine.tenant, now(), BATCH).await {
            Ok(round) => round,
            Err(_) => {
                tracing::error!("cannot claim jobs");
                vec![]
            }
        };
        let claimed = round.len();
        for (index, job) in round.into_iter().enumerate() {
            if off_lane(&job.kind) {
                // A review or a lookup waits seconds on outside services:
                // never in a lane, where it would hold up this round's sends.
                let engine = engine.clone();
                tokio::spawn(async move {
                    if contain_job(&engine, &job, &pace, execute_job(&engine, &job))
                        .await
                        .is_err()
                    {
                        tracing::error!(job_id=%job.id,kind=%job.kind,"off-lane job failed; retained until lease expiry");
                    }
                });
                continue;
            }
            // Acknowledgements have no chat; give each its own lane.
            // An administrator action on one member goes in that
            // member's lane (10-01): a flood's mutes and approvals
            // run side by side instead of one at a time in the
            // group's, which held up the round for minutes.
            let lane = if job.chat == 0 {
                (-(index as i64) - 1, 0)
            } else {
                (job.chat, member_lane(&job))
            };
            lanes.entry(lane).or_default().push(job);
        }
        if claimed > 0 {
            futures_util::future::join_all(
                lanes
                    .into_values()
                    .map(|lane| execute_lane_with(&engine, lane, Some(&beat), &pace)),
            )
            .await;
        }
        if claimed == BATCH {
            continue;
        }
        // Due-time jobs (scheduled sends, delayed deletes) still need the timer;
        // fresh sends arrive through the wake.
        tokio::select! {
            _=cancel.cancelled()=>break,
            _=wake.notified()=>{},
            _=tokio::time::sleep(std::time::Duration::from_millis(350))=>{},
        }
    }
}
/// The member an administrator action is on (禁言、批准、拒絕、封禁、解封、
/// 升降): its lane in the job runner, apart from the chat's other members'.
/// Messages and deletions keep the chat's lane (0), so a chat's messages stay
/// in order and its deletions are sent together; one member's actions stay
/// in order in their lane, and those that must follow one another are
/// chained anyway (a kick's unban waits for its ban).
pub fn member_lane(job: &Job) -> i64 {
    if job.kind != "telegram" {
        return 0;
    }
    match job.body["method"].as_str() {
        Some(
            "restrictChatMember"
            | "banChatMember"
            | "unbanChatMember"
            | "approveChatJoinRequest"
            | "declineChatJoinRequest"
            | "promoteChatMember",
        ) => job.body["body"]["user_id"].as_i64().unwrap_or(0),
        _ => 0,
    }
}
async fn reaction_job_current(engine: &Engine, job: &Job) -> Result<bool> {
    let attempts: Option<i64> = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT attempts FROM jobs WHERE tenant=? AND id=? AND state='running'"),
    )
    .bind(&job.tenant)
    .bind(&job.id)
    .fetch_optional(&engine.db.pool)
    .await?;
    Ok(attempts == Some(job.attempts))
}
async fn reaction_authorization(
    engine: &Engine,
    job: &Job,
    guard: &Value,
    at: i64,
) -> Result<bool> {
    if !reaction_job_current(engine, job).await? {
        return Ok(false);
    }
    let (state, error, due) =
        match reaction::authorize_job(&engine.db, engine.api.as_ref(), job, guard, engine.bot_id)
            .await
        {
            Ok(true) => return reaction_job_current(engine, job).await,
            Ok(false) => ("cancelled", "reviewer or target permissions changed", at),
            // Permission queries are read-only: no moderation request has been sent yet.
            Err(_) => (
                if job.attempts < 5 {
                    "pending"
                } else {
                    "failed"
                },
                "permission check unavailable; no action sent",
                at + 5,
            ),
        };
    sqlx::query(&engine.db.sql("UPDATE jobs SET state=?,last_error=?,due_at=?,lease_until=0 WHERE tenant=? AND id=? AND state='running' AND attempts=?"))
        .bind(state).bind(error).bind(due).bind(&job.tenant).bind(&job.id).bind(job.attempts).execute(&engine.db.pool).await?;
    Ok(false)
}
pub async fn execute_job(engine: &Engine, job: &Job) -> Result<()> {
    execute_job_clock(engine, job, now_millis(), true).await
}
pub async fn execute_job_at(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    execute_job_at_ms(engine, job, at * 1000).await
}
pub async fn execute_job_at_ms(engine: &Engine, job: &Job, at_ms: i64) -> Result<()> {
    execute_job_clock(engine, job, at_ms, false).await
}
async fn execute_job_clock(engine: &Engine, job: &Job, at_ms: i64, real_time: bool) -> Result<()> {
    let _guard = engine.gate.read().await;
    execute_job_inner(engine, job, at_ms, real_time).await
}
/// Record a send's outcome on its job: done, retry after a rate limit, failed
/// (with the plain-emoji resend, a refused recording's file and the reject
/// fallback), quarantined, or uncertain.
async fn record_result(
    engine: &Engine,
    job: &Job,
    result: Result<Value, ApiError>,
    at: i64,
    at_ms: i64,
    real_time: bool,
    began: std::time::Instant,
) -> Result<()> {
    match result {
        Ok(response) => {
            delivery::received_at_ms(
                &engine.db,
                job,
                &response,
                at_ms
                    + if real_time {
                        began.elapsed().as_millis() as i64
                    } else {
                        0
                    },
            )
            .await?;
            delivery::finish(&engine.db, &job.tenant, &job.id, at).await?;
        }
        Err(ApiError::Rejected {
            code: 429,
            retry_after,
        }) => {
            engine
                .db
                .finish_job(
                    &job.id,
                    if job.attempts < 10 {
                        "pending"
                    } else {
                        "failed"
                    },
                    "platform rate limit",
                    at + retry_after.unwrap_or(30).clamp(1, 3600) as i64,
                )
                .await?
        }
        Err(ApiError::Rejected { code, .. }) => {
            // Premium emoji need the bot owner's Premium; when the platform
            // rejects such a message, resend it once without them. The plain
            // copy takes the original's place (R22/R28): what waited on the
            // original waits on the copy, which keeps the reject fallback and
            // the after-send hooks, so a private menu that goes through plain
            // keeps its group notice and gets no fallback.
            if code == 400
                && crate::bot::emoji::has_premium(&job.body["body"])
                && !job.id.ends_with(":plain")
            {
                let mut plain = job.body.clone();
                plain["body"] = crate::bot::emoji::strip_effect(&job.body["body"]);
                engine
                    .db
                    .replace_failed_job(
                        &job.tenant,
                        &job.id,
                        "premium emoji rejected; resent plain",
                        &format!("{}:plain", job.id),
                        job.chat,
                        &plain,
                        at,
                    )
                    .await?;
                tracing::warn!(job_id=%job.id, "premium emoji rejected; resending plain");
                return Ok(());
            }
            // A verification's recording refused as a voice message goes
            // again, once, as a file in its place (the same way).
            if code == 400
                && let Some(file) = auth::voice_as_file(&job.body)
            {
                engine
                    .db
                    .replace_failed_job(
                        &job.tenant,
                        &job.id,
                        "voice message refused; resent as a file",
                        &format!("{}:file", job.id),
                        job.chat,
                        &file,
                        at,
                    )
                    .await?;
                tracing::warn!(job_id=%job.id, "voice message refused; resending as a file");
                return Ok(());
            }
            engine
                .db
                .finish_job(
                    &job.id,
                    "failed",
                    &format!("platform rejected request: {code}"),
                    at,
                )
                .await?;
            // 群內廣告: the group's ad notes the refusal (a refused edit or
            // pin may mean it was deleted; see groupad::rejected).
            if let Some(guard) = job.body["body"].get("_group_ad")
                && let Err(error) =
                    crate::content::groupad::rejected(engine, job, guard, code, at).await
            {
                tracing::warn!(job_id=%job.id, error=%error, "group ad not updated after a refusal");
            }
            let fallback = job.body["body"]
                .get("_on_reject")
                .and_then(|f| serde_json::from_value::<Effect>(f.clone()).ok());
            // Only a private chat that refuses the bot (403: never opened, or
            // blocked) falls back to the group notice; another rejection is a
            // malformed request, for the logs rather than the group.
            if code != 403 {
                if fallback.is_some() {
                    tracing::warn!(job_id=%job.id, code, "private menu rejected; no group fallback");
                }
            } else if let Some(fallback) = fallback {
                engine
                    .db
                    .enqueue(
                        &format!("{}:reject", job.id),
                        &Scope {
                            tenant: job.tenant.clone(),
                            chat: fallback.body["chat_id"].as_i64().unwrap_or(0),
                        },
                        "telegram",
                        &serde_json::to_value(fallback)?,
                        at,
                    )
                    .await?;
            }
        }
        Err(ApiError::ScopeDenied) => {
            engine
                .db
                .finish_job(
                    &job.id,
                    "quarantined",
                    "outside deployment scope; request was not sent",
                    at,
                )
                .await?;
        }
        Err(ApiError::Transport | ApiError::InvalidResponse) => {
            engine
                .db
                .finish_job(
                    &job.id,
                    "uncertain",
                    "network outcome unknown; manual review required",
                    at,
                )
                .await?
        }
    }
    Ok(())
}
/// Send a lane's deferred deletions together: one `deleteMessages` per chat for
/// up to 100 messages (a lone deletion goes out unchanged), then record the
/// outcome on every job as if it had been sent alone. A burst of spam is then
/// cleaned with one or two requests instead of one request per message.
async fn flush_deletes(engine: &Engine, pending: Vec<Deferred>) {
    let mut groups: Vec<Vec<Deferred>> = vec![];
    for deferred in pending {
        let slot = groups.iter_mut().find(|group| {
            group[0].effect.body["chat_id"] == deferred.effect.body["chat_id"]
                && group.iter().map(|d| d.ids.len()).sum::<usize>() + deferred.ids.len() <= 100
        });
        match slot {
            Some(group) => group.push(deferred),
            None => groups.push(vec![deferred]),
        }
    }
    for group in groups {
        let effect = if group.len() == 1 {
            group[0].effect.clone()
        } else {
            let ids: Vec<i64> = group.iter().flat_map(|d| d.ids.iter().copied()).collect();
            Effect::new(
                "deleteMessages",
                json!({"chat_id":group[0].effect.body["chat_id"],"message_ids":ids}),
            )
        };
        let began = std::time::Instant::now();
        let at_ms = now_millis();
        // 送出限速器: deletions count as moderation, first in line.
        let target = effect.body["chat_id"].as_i64().unwrap_or(0);
        if let Err(wait_ms) = crate::floodgate::pacer::admit(
            engine.bot_id,
            target,
            &effect.method,
            crate::floodgate::pacer::Class::Interactive,
            false,
            at_ms,
        ) {
            for deferred in &group {
                if engine
                    .db
                    .defer_job(&deferred.job.id, at_ms / 1000 + (wait_ms + 999) / 1000)
                    .await
                    .is_err()
                {
                    tracing::error!(job_id=%deferred.job.id, "paced deletion not put back; retained until lease expiry");
                }
            }
            continue;
        }
        let result = engine.api.call(&effect.method, effect.body).await;
        if group.len() > 1 {
            tracing::info!(jobs = group.len(), "deletions sent together");
        }
        for deferred in &group {
            if record_result(
                engine,
                &deferred.job,
                result.clone(),
                at_ms / 1000,
                at_ms,
                true,
                began,
            )
            .await
            .is_err()
            {
                tracing::error!(job_id=%deferred.job.id, "deletion outcome not recorded; retained until lease expiry");
            }
        }
    }
}
/// Run one chat's claimed jobs in order. Consecutive deletions are checked one
/// by one and then sent together, all under one gate so a migration cannot slip
/// in between the checks and the send; every other job runs alone as before.
pub async fn execute_lane(engine: &Engine, lane: Vec<Job>) {
    execute_lane_with(engine, lane, None, &Pace::default()).await
}
/// `execute_lane` with the job runner's heartbeat, touched after each job,
/// and each job time-limited with its panics contained (R73).
pub async fn execute_lane_with(engine: &Engine, lane: Vec<Job>, beat: Option<&Beat>, pace: &Pace) {
    let mut lane = lane.into_iter().peekable();
    while let Some(job) = lane.next() {
        let _guard = engine.gate.read().await;
        if is_deletion(&job) {
            let mut run = vec![job];
            while lane.peek().is_some_and(is_deletion) {
                run.extend(lane.next());
            }
            let mut deletes = vec![];
            for job in &run {
                let checked = execute_job_with(engine, job, now_millis(), true, Some(&mut deletes));
                if contain_job(engine, job, pace, checked).await.is_err() {
                    tracing::error!(job_id=%job.id,"job processing failed; retained until lease expiry");
                }
                if let Some(beat) = beat {
                    beat.touch();
                }
            }
            flush_deletes(engine, deletes).await;
        } else if contain_job(
            engine,
            &job,
            pace,
            execute_job_with(engine, &job, now_millis(), true, None),
        )
        .await
        .is_err()
        {
            tracing::error!(job_id=%job.id,"job processing failed; retained until lease expiry");
        }
        if let Some(beat) = beat {
            beat.touch();
        }
    }
}
/// Run one claimed job within `pace.job_timeout`, containing a panic (R73),
/// so the rest of its lane goes on. A telegram send that panicked or ran out
/// of time may have reached the platform: it is marked uncertain, never sent
/// blindly again. Other work is retried in 30 seconds, failed after five
/// attempts. A job already finished, or claimed again, is left as it is.
async fn contain_job(
    engine: &Engine,
    job: &Job,
    pace: &Pace,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    let failure =
        match tokio::time::timeout(pace.job_timeout, AssertUnwindSafe(work).catch_unwind()).await {
            Ok(Ok(result)) => return result,
            Ok(Err(panic)) => {
                let message = supervisor::panic_message(&*panic);
                tracing::error!(job_id=%job.id, kind=%job.kind, panic=%message, "job panicked");
                supervisor::record_event(
                    &engine.db,
                    &engine.tenant,
                    "runtime_panic",
                    "job",
                    &format!("{}: {message}", job.kind),
                    0,
                )
                .await;
                "job panicked"
            }
            Err(_) => {
                tracing::error!(job_id=%job.id, kind=%job.kind, "job timed out");
                supervisor::record_event(
                    &engine.db,
                    &engine.tenant,
                    "runtime_stall",
                    "job",
                    &format!("{} ran past {}s", job.kind, pace.job_timeout.as_secs()),
                    0,
                )
                .await;
                "job timed out"
            }
        };
    let at = now();
    let (state, error, due) = if job.kind == "telegram" {
        ("uncertain", format!("{failure}; outcome unknown"), at)
    } else if job.attempts < 5 {
        ("pending", format!("{failure}; retrying"), at + 30)
    } else {
        ("failed", failure.to_string(), at)
    };
    // Only this claim of the job: one whose claim ran out may have been
    // claimed again meanwhile, and that run is left alone.
    sqlx::query(&engine.db.sql("UPDATE jobs SET state=?,last_error=?,due_at=?,lease_until=0 WHERE tenant=? AND id=? AND state='running' AND attempts=?"))
        .bind(state)
        .bind(error)
        .bind(due)
        .bind(&job.tenant)
        .bind(&job.id)
        .bind(job.attempts)
        .execute(&engine.db.pool)
        .await?;
    Ok(())
}
async fn execute_job_inner(engine: &Engine, job: &Job, at_ms: i64, real_time: bool) -> Result<()> {
    execute_job_with(engine, job, at_ms, real_time, None).await
}
/// A plain deletion whose checks passed, waiting to be sent with the lane's
/// other deletions (see `flush_deletes`).
struct Deferred {
    job: Job,
    effect: Effect,
    ids: Vec<i64>,
}
/// Message ids of a plain deletion (no guards, nothing but the chat and ids).
fn delete_ids(effect: &Effect) -> Option<Vec<i64>> {
    let body = effect.body.as_object()?;
    if !body
        .keys()
        .all(|k| matches!(k.as_str(), "chat_id" | "message_id" | "message_ids"))
    {
        return None;
    }
    match effect.method.as_str() {
        "deleteMessage" => Some(vec![body.get("message_id")?.as_i64()?]),
        "deleteMessages" => body
            .get("message_ids")?
            .as_array()?
            .iter()
            .map(Value::as_i64)
            .collect(),
        _ => None,
    }
}
fn is_deletion(job: &Job) -> bool {
    job.kind == "telegram"
        && matches!(
            job.body["method"].as_str(),
            Some("deleteMessage" | "deleteMessages")
        )
}
async fn execute_job_with(
    engine: &Engine,
    job: &Job,
    at_ms: i64,
    real_time: bool,
    deletes: Option<&mut Vec<Deferred>>,
) -> Result<()> {
    let began = std::time::Instant::now();
    let at = at_ms / 1000;
    if job.tenant != engine.tenant {
        bail!("job belongs to a different tenant");
    }
    let held = migration::held_chats(&engine.db, &engine.tenant).await?;
    if held.contains(&job.chat) || migration::held_reference(&held, &job.body) {
        engine
            .db
            .finish_job(
                &job.id,
                "quarantined",
                "group migration pending or old scope; retained without execution",
                at,
            )
            .await?;
        return Ok(());
    }
    let allowed = engine.access.unrestricted()
        || if job.kind == "telegram" {
            let effect: Effect = serde_json::from_value(job.body.clone())?;
            (job.chat == 0 || engine.access.chat(job.chat))
                && engine
                    .access
                    .authorize(&engine.db, &engine.tenant, &effect.method, &effect.body, at)
                    .await?
        } else if job.kind == "delivery_finish" && job.chat == 0 {
            // A saved callback acknowledgement has no chat-side completion hook.
            let source: Option<String> = sqlx::query_scalar(&engine.db.sql("SELECT body FROM jobs WHERE tenant=? AND id=? AND chat_id=0 AND kind='telegram' AND state IN ('delivered','done')"))
            .bind(&engine.tenant).bind(job.body["source"].as_str().unwrap_or("")).fetch_optional(&engine.db.pool).await?;
            source
                .and_then(|s| serde_json::from_str::<Effect>(&s).ok())
                .is_some_and(|e| {
                    e.method == "answerCallbackQuery"
                        && e.body
                            .as_object()
                            .is_some_and(|o| o.keys().all(|k| !k.starts_with('_')))
                })
        } else {
            engine.access.chat(job.chat)
        };
    if !allowed {
        engine
            .db
            .finish_job(
                &job.id,
                "quarantined",
                "outside deployment scope; retained without execution",
                at,
            )
            .await?;
        return Ok(());
    }
    let scope = Scope {
        tenant: job.tenant.clone(),
        chat: job.chat,
    };
    match job.kind.as_str() {
        "telegram" => {
            // Its state, and whether the pacer put it back to wait before
            // (it then keeps its turn; see `pacer::admit`).
            let row: Option<(String, String)> = sqlx::query_as(
                &engine
                    .db
                    .sql("SELECT state,last_error FROM jobs WHERE tenant=? AND id=?"),
            )
            .bind(&job.tenant)
            .bind(&job.id)
            .fetch_optional(&engine.db.pool)
            .await?;
            let (state, waited) = match &row {
                Some((state, error)) => (Some(state.as_str()), error == "paced"),
                None => (None, false),
            };
            if state == Some("delivered") {
                return delivery::finish(&engine.db, &job.tenant, &job.id, at).await;
            }
            if state != Some("running") {
                return Ok(());
            }
            let mut effect: Effect = serde_json::from_value(job.body.clone())?;
            if effect.body.get("_group_transition").is_some() {
                let Some(prepared) = group::prepare(engine, job, &effect, at).await? else {
                    return Ok(());
                };
                effect = prepared;
            }
            if let Some(guard) = effect.body.get("_group_delete")
                && !group::check_delete(engine, job, guard, at).await?
            {
                return Ok(());
            }

            if effect.method == "approveChatJoinRequest" {
                let settings: auth::Settings = engine.db.settings(&scope, "verification").await?;
                if reaction::listed(
                    &engine.db,
                    &scope,
                    effect.body["user_id"]
                        .as_i64()
                        .context("missing join user")?,
                    settings.block_blacklist,
                )
                .await?
                {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "join policy now blocks this user", at)
                        .await?;
                    return Ok(());
                }
            }
            if let Some(guard) = effect.body.get("_reaction_revision") {
                let test = reaction::get(
                    &engine.db,
                    &job.tenant,
                    guard["id"].as_str().context("missing reaction test")?,
                )
                .await?;
                if Some(test.revision) != guard["revision"].as_i64() {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "reaction view superseded", at)
                        .await?;
                    return Ok(());
                }
            }
            if let Some(guard) = effect.body.get("_reaction_action")
                && !reaction_authorization(engine, job, guard, at).await?
            {
                return Ok(());
            }
            if let Some(guard) = effect.body.get("_blacklist_gate") {
                let settings: auth::Settings = engine.db.settings(&scope, "verification").await?;
                if !reaction::listed(
                    &engine.db,
                    &scope,
                    guard["user"].as_i64().context("missing blacklisted user")?,
                    settings.block_blacklist,
                )
                .await?
                {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "blacklist policy changed", at)
                        .await?;
                    return Ok(());
                }
            }
            if let Some(guard) = effect
                .body
                .as_object_mut()
                .and_then(|o| o.remove("_content_revision"))
            {
                let record = library::get(
                    &engine.db,
                    &job.tenant,
                    guard["id"].as_str().context("missing content id")?,
                )
                .await?;
                // 立即發送 (manual) also goes out while the message is switched off.
                let sendable = record.state == "active"
                    || (guard["manual"] == true && record.state == "draft");
                if !sendable || Some(record.revision) != guard["revision"].as_i64() {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "content changed or disabled", at)
                        .await?;
                    return Ok(());
                }
            }
            if let Some(guard) = effect.body.get("_member_visit") {
                let target = engine.scope(guard["chat"].as_i64().unwrap_or(scope.chat));
                let allow_left = effect.method == "unbanChatMember"
                    && effect.body["only_if_banned"] == true
                    && guard["allow_left"] == true;
                if !welcome::matches_visit(
                    &engine.db,
                    &target,
                    guard["user"].as_i64().context("missing member")?,
                    guard["cycle"].as_str().context("missing visit")?,
                    allow_left,
                )
                .await?
                {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "member visit ended", at)
                        .await?;
                    return Ok(());
                }
            }
            if let Some(guard) = effect.body.get("_verification") {
                let target = engine.scope(guard["chat"].as_i64().unwrap_or(scope.chat));
                if !auth::current(
                    &engine.db,
                    &target,
                    guard["user"].as_i64().context("missing user")?,
                    guard["nonce"].as_str().context("missing nonce")?,
                    guard["state"]
                        .as_str()
                        .context("missing verification state")?,
                )
                .await?
                {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "verification superseded", at)
                        .await?;
                    return Ok(());
                }
            }
            // 入群驗證逾時的踢出 (10-08): its ban ends by itself, a minute
            // from this send.
            auth::timed_kick(
                &mut effect,
                if real_time {
                    (at_ms + began.elapsed().as_millis() as i64) / 1000
                } else {
                    at
                },
            );
            // 群內廣告 (09-28): the group's ad changed, or it has one already.
            if let Some(guard) = effect.body.get("_group_ad")
                && !crate::content::groupad::current(engine, job, guard).await?
            {
                engine
                    .db
                    .finish_job(&job.id, "cancelled", "group ad changed", at)
                    .await?;
                return Ok(());
            }
            if let Some(guard) = effect.body.get("_lottery_state") {
                let (_, _, state) = lottery::get(
                    &engine.db,
                    &job.tenant,
                    guard["id"].as_str().context("missing lottery id")?,
                )
                .await?;
                if Some(state.as_str()) != guard["state"].as_str() {
                    engine
                        .db
                        .finish_job(&job.id, "cancelled", "lottery state changed", at)
                        .await?;
                    return Ok(());
                }
            }
            // 訪客機器人全群封禁 (10-08): not where the bot is a member, nor
            // where it is banned for good already.
            if effect.body.get("_guest_ban").is_some()
                && let Some(reason) = crate::moderation::guest::spared(engine, &effect).await?
            {
                engine
                    .db
                    .finish_job(&job.id, "cancelled", reason, at)
                    .await?;
                return Ok(());
            }
            // 保護名單 (10-26): the bot's owners and the people on its
            // 授權名單 are never banned, removed or muted, whatever asked
            // for it. Asked before a manual unmute's empty permissions are
            // filled in, so that a lift is never taken for a mute.
            if let Some(member) = crate::moderation::protection::target(&effect)
                && engine.protects(member).await?
            {
                engine
                    .db
                    .audit(
                        &scope,
                        member,
                        "protected_member_spared",
                        &json!({"method":effect.method,"job":job.id}),
                    )
                    .await?;
                engine
                    .db
                    .finish_job(&job.id, "cancelled", "protected member", at)
                    .await?;
                return Ok(());
            }
            if effect.body.get("_manual_moderation").is_some() {
                let checked_at = if real_time {
                    (at_ms + began.elapsed().as_millis() as i64) / 1000
                } else {
                    at
                };
                let Some(prepared) =
                    crate::moderation::manual::prepare(engine, job, &effect, checked_at, real_time)
                        .await?
                else {
                    return Ok(());
                };
                effect = prepared;
            }
            if effect.body.get("_automatic_moderation").is_some() {
                let checked_at = if real_time {
                    (at_ms + began.elapsed().as_millis() as i64) / 1000
                } else {
                    at
                };
                let Some(prepared) = crate::moderation::automatic::prepare(
                    engine, job, &effect, checked_at, real_time,
                )
                .await?
                else {
                    return Ok(());
                };
                effect = prepared;
            }
            let upload = effect
                .body
                .as_object_mut()
                .and_then(|o| o.remove("_upload"));
            // A card photo's bookkeeping, for the per-member card cache.
            let card = effect.body.get("_card").cloned();
            // What goes on the moderation log once the platform accepts it.
            let logged = crate::moderation::modlog::from_effect(&effect);
            if let Some(body) = effect.body.as_object_mut() {
                body.retain(|key, _| !key.starts_with('_'));
            }
            // In a job lane a plain deletion is sent together with the lane's other
            // deletions; everything above (scope, state, guards) has been checked.
            if upload.is_none()
                && let Some(deletes) = deletes
                && let Some(ids) = delete_ids(&effect)
            {
                deletes.push(Deferred {
                    job: job.clone(),
                    effect,
                    ids,
                });
                return Ok(());
            }
            // 送出限速器 (10-01): Telegram's limits kept on this side; a send
            // that must wait goes back to the queue without using an attempt.
            if real_time {
                let target = effect.body["chat_id"].as_i64().unwrap_or(job.chat);
                let class = crate::floodgate::pacer::class_of(&job.body);
                let now_ms = at_ms + began.elapsed().as_millis() as i64;
                if let Err(wait_ms) = crate::floodgate::pacer::admit(
                    engine.bot_id,
                    target,
                    &effect.method,
                    class,
                    waited,
                    now_ms,
                ) {
                    engine
                        .db
                        .defer_job(&job.id, now_ms / 1000 + (wait_ms + 999) / 1000)
                        .await?;
                    return Ok(());
                }
            }
            // 訪客機器人補刪 (10-06): a message sent to a group is this
            // bot's own number there.
            let flight = engine.lookups.guests.sending(&effect.method, &effect.body);
            let result = if let Some(upload) = upload {
                let bytes =
                    STANDARD.decode(upload["base64"].as_str().context("missing upload")?)?;
                engine
                    .api
                    .upload(
                        &effect.method,
                        upload["field"].as_str().context("missing upload field")?,
                        bytes,
                        upload["filename"].as_str().unwrap_or("file.bin"),
                        effect.body,
                    )
                    .await
            } else {
                engine.api.call(&effect.method, effect.body).await
            };
            if let Some(flight) = flight {
                flight.landed(
                    &result,
                    at_ms
                        + if real_time {
                            began.elapsed().as_millis() as i64
                        } else {
                            0
                        },
                );
            }
            if let Some(card) = &card {
                crate::bot::cards::record_sent(&job.tenant, card, &result);
                crate::bot::cards::after_sent(engine, card, &result);
            }
            // Recorded under the job's id, so a job run twice records once. The
            // action is done either way: a record that cannot be written is
            // only reported, never a reason to send it again.
            if result.is_ok()
                && let Some(entry) = &logged
                && let Err(error) =
                    crate::moderation::modlog::record(&engine.db, &scope, &job.id, entry, at).await
            {
                tracing::warn!(job_id = %job.id, error = %error, "moderation log not written");
            }
            record_result(engine, job, result, at, at_ms, real_time, began).await?;
        }
        "reaction_close" => {
            let finished = reaction::close(
                &engine.db,
                &job.tenant,
                job.body["id"].as_str().context("missing test")?,
                at,
            )
            .await?;
            engine
                .db
                .finish_job(
                    &job.id,
                    if finished { "done" } else { "pending" },
                    "",
                    at + 1,
                )
                .await?;
        }
        "reaction_blacklist" => {
            if reaction_authorization(engine, job, &job.body, at).await? {
                reaction::add_blacklist(&engine.db, job, at).await?;
            }
        }
        "delivery_finish" => {
            delivery::finish(
                &engine.db,
                &job.tenant,
                job.body["source"]
                    .as_str()
                    .context("missing delivery source")?,
                at,
            )
            .await?;
            engine.db.finish_job(&job.id, "done", "", at).await?;
        }
        "ai_review" => crate::moderation::ai::run(engine, job, at).await?,
        // AI 審核's deadline for the self-service sum (10-05): two quick
        // reads, in its group's lane.
        crate::moderation::ai::APPEAL_END => {
            crate::moderation::ai::appeal_end(engine, job, at).await?
        }
        "query" => crate::query::run(engine, job, at).await?,
        "ai_probe" => crate::bot::aiservice::run_probe(engine, job, at).await?,
        "nsfw_check" => crate::moderation::nsfw::run(engine, job, at).await?,
        "verify_judge" => crate::moderation::smart::run(engine, job, at).await?,
        "group_ad" => crate::content::groupad::run(engine, job, at).await?,
        // 廣播 (10-19): the count and report of a batch, once its sends are
        // done.
        crate::bot::broadcast::REPORT => crate::bot::broadcast::run_report(engine, job, at).await?,
        crate::moderation::guest::KIND => {
            crate::moderation::guest::run(engine, job, at_ms, real_time.then_some(began)).await?
        }
        "ai_chat" => {
            // Its deletions and cool-downs count from when it sends, after
            // the model's wait (aichat::Clock).
            let clock = crate::engagement::aichat::Clock::new(at_ms, real_time.then_some(began));
            crate::engagement::aichat::run(engine, job, clock).await?
        }
        "verify_timeout" => {
            auth::expire(
                &engine.db,
                &scope,
                job.body["user"].as_i64().context("missing user")?,
                job.body["nonce"].as_str().context("missing nonce")?,
                at,
            )
            .await?;
            engine.db.finish_job(&job.id, "done", "", at).await?;
        }
        "lottery_draw" => {
            let id = job.body["id"].as_str().context("missing lottery")?;
            let (_, _, state) = lottery::get(&engine.db, &job.tenant, id).await?;
            if state == "active" {
                lottery::draw(&engine.db, &scope, id, at).await?;
            }
            engine.db.finish_job(&job.id, "done", "", at).await?;
        }
        "announcement" => {
            let announcements: Vec<Announcement> =
                engine.db.settings(&scope, "announcements").await?;
            if let Some(item) = announcements
                .iter()
                .find(|v| v.enabled && v.id == job.body["id"].as_str().unwrap_or(""))
            {
                let effect = item.content.render(scope.chat, None, "")?;
                let mut tx = engine.db.pool.begin().await?;
                engine
                    .db
                    .enqueue_tx(
                        &mut tx,
                        &format!("{}:send", job.id),
                        &job.tenant,
                        job.chat,
                        "telegram",
                        &serde_json::to_value(effect)?,
                        at,
                    )
                    .await?;
                if let Some(next) = item.schedule.next_after(at)? {
                    engine
                        .db
                        .enqueue_tx(
                            &mut tx,
                            &format!("{}:announce:{}:{next}", scope.tenant, item.id),
                            &job.tenant,
                            job.chat,
                            "announcement",
                            &json!({"id":item.id}),
                            next,
                        )
                        .await?;
                }
                tx.commit().await?;
            }
            engine.db.finish_job(&job.id, "done", "", at).await?;
        }
        _ => {
            engine
                .db
                .finish_job(&job.id, "failed", "unknown job kind", at)
                .await?
        }
    }
    Ok(())
}
async fn scheduler(engine: Engine, main: bool, beat: Beat, cancel: CancellationToken) {
    while !cancel.is_cancelled() {
        beat.touch();
        match tokio::time::timeout(SCHEDULE_TIMEOUT, schedule_once(&engine, now())).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => tracing::warn!("scheduler reconciliation failed; will retry"),
            Err(_) => tracing::warn!("scheduler reconciliation timed out; will retry"),
        }
        // A clone sells no clones: only the deployment's own bot settles them.
        if main {
            // Paid cloning: one chain lookup per round for every unpaid order.
            match crate::payments::trc20::poll(&engine.db, &engine.tenant, now()).await {
                Ok(n) if n > 0 => tracing::info!(fulfilled = n, "trc20 orders settled"),
                Ok(_) => {}
                Err(error) => tracing::warn!(error=%error, "trc20 poll failed; will retry"),
            }
            // Paid clones ending within three days: one private reminder each.
            if crate::payments::trc20::remind_expiring(&engine.db, &engine.tenant, now())
                .await
                .is_err()
            {
                tracing::warn!("clone expiry reminders deferred; will retry");
            }
        }
        tokio::select! {_=cancel.cancelled()=>break,_=tokio::time::sleep(std::time::Duration::from_secs(30))=>{}}
    }
}
pub async fn schedule_once(engine: &Engine, at: i64) -> Result<()> {
    let _guard = engine.gate.read().await;
    // AI 助手's conversations past 24 hours and fortunes past eight days go
    // in every group, the assistant on or not (its page says so).
    if let Err(error) = crate::engagement::aichat::prune(&engine.db, &engine.tenant, at).await {
        tracing::warn!(error = %error, "ai assistant records not cleared; will retry");
    }
    // AI 審核's finished reviews go a day after, with the message texts they
    // carry (10-02, the user: 「舊的判定一天後就刪掉」).
    if let Err(error) = crate::moderation::ai::prune(&engine.db, &engine.tenant, at).await {
        tracing::warn!(error = %error, "old ai reviews not cleared; will retry");
    }
    // 處置紀錄 past 90 days, once a day (09-28); with it 表情回應上限's daily
    // counts past 31 days (10-04).
    if crate::moderation::modlog::prune_due(&engine.tenant, at) {
        if let Err(error) = crate::moderation::modlog::prune(&engine.db, &engine.tenant, at).await {
            tracing::warn!(error = %error, "moderation log not cleared; will retry tomorrow");
        }
        if let Err(error) =
            crate::moderation::reactlimit::prune(&engine.db, &engine.tenant, at).await
        {
            tracing::warn!(error = %error, "old reaction counts not cleared; will retry tomorrow");
        }
    }
    // 群內廣告 (09-28): each group's ad checked every 30 minutes.
    if let Err(error) = crate::content::groupad::schedule(engine, at).await {
        tracing::warn!(error = %error, "group ad checks not queued; will retry");
    }
    library::schedule_scoped(&engine.db, &engine.tenant, at, &engine.access).await?;
    let chats: Vec<i64> = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT chat_id FROM chats WHERE tenant=? AND active=1"),
    )
    .bind(&engine.tenant)
    .fetch_all(&engine.db.pool)
    .await?;
    for chat in chats {
        if !engine.access.chat(chat) || migration::blocked(&engine.db, &engine.tenant, chat).await?
        {
            continue;
        }
        let scope = engine.scope(chat);
        if group::reconcile(engine, &scope, at).await.is_err() {
            tracing::warn!(chat_id = chat, "group permission reconciliation deferred");
        }
        let announcements: Vec<Announcement> = engine.db.settings(&scope, "announcements").await?;
        for item in announcements.iter().filter(|a| a.enabled) {
            let prefix = format!("{}:announce:{}:%", engine.tenant, item.id);
            let exists:i64=sqlx::query_scalar(&engine.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ? AND state IN ('pending','running')")).bind(&engine.tenant).bind(prefix).fetch_one(&engine.db.pool).await?;
            if exists == 0
                && let Some(next) = item.schedule.next_after(at)?
            {
                engine
                    .db
                    .enqueue(
                        &format!("{}:announce:{}:{next}", engine.tenant, item.id),
                        &scope,
                        "announcement",
                        &json!({"id":item.id}),
                        next,
                    )
                    .await?;
            }
        }
    }
    Ok(())
}
