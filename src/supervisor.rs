//! Background loops under supervision (R73). The loops of `serve` (lease,
//! poll, work, jobs, scheduler, and since 10-01 防洪排隊's floodgate) run as
//! children of `supervise`: a loop that panics is restarted, a loop whose
//! heartbeat goes stale is aborted and restarted, and a loop that keeps
//! failing either stops the service (so the container restarts it) or keeps
//! restarting at the slowest pace. `readiness` folds the heartbeats, the
//! restart state and the inbox backlog into /readyz; `WatchdogState` decides
//! when a lasting failure is worth a process restart.
use crate::{
    config::{Mode, optional},
    db::{Database, now_millis},
    model::Scope,
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    any::Any,
    collections::{BTreeMap, VecDeque},
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

/// How long an aborted loop may take to stop before the service gives up on
/// it (a loop stuck outside an await point cannot be aborted).
const ABORT_WAIT: Duration = Duration::from_secs(10);
/// Readiness wants a successful poll within this window.
pub const POLL_FRESH: Duration = Duration::from_secs(120);
/// A lease renewal that keeps failing is given up this long after the last
/// renewal; the lease itself lasts 90 seconds.
pub const LEASE_GRACE_SECONDS: i64 = 60;
/// Each database check inside readiness.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
/// Writing one runtime event.
const RECORD_TIMEOUT: Duration = Duration::from_secs(5);
/// Past a loop's stall threshold and the abort wait, how long the supervisor
/// gets to restart it or to stop the service (about 35 seconds of shutdown)
/// before `last_resort` ends the process.
const LAST_RESORT_MARGIN: Duration = Duration::from_secs(90);

/// A loop's heartbeat: when it last showed progress.
#[derive(Clone)]
pub struct Beat(Arc<BeatInner>);
struct BeatInner {
    origin: Instant,
    /// Milliseconds since `origin` at the last touch; `u64::MAX` for never.
    last: AtomicU64,
}
impl Default for Beat {
    fn default() -> Self {
        Self(Arc::new(BeatInner {
            origin: Instant::now(),
            last: AtomicU64::new(u64::MAX),
        }))
    }
}
impl Beat {
    pub fn touch(&self) {
        let elapsed = self.0.origin.elapsed().as_millis() as u64;
        self.0.last.store(elapsed, Ordering::Relaxed);
    }
    /// Time since the last touch; `None` when never touched.
    pub fn age(&self) -> Option<Duration> {
        let last = self.0.last.load(Ordering::Relaxed);
        (last != u64::MAX).then(|| {
            self.0
                .origin
                .elapsed()
                .saturating_sub(Duration::from_millis(last))
        })
    }
}

/// Deployment tuning of the watchdog and of readiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// GOUER_WATCHDOG_EXIT_SECONDS: how long a restartable failure may last
    /// before the process exits for its container to restart it; zero (the
    /// default, for places without a restart policy) never exits.
    pub exit_after: Duration,
    /// GOUER_STALL_SECONDS: a work or jobs heartbeat older than this is a
    /// stuck loop (the scheduler gets three times as long).
    pub stall: Duration,
    /// GOUER_READY_MAX_BACKLOG: pending inbox rows; zero skips the check.
    pub max_backlog: i64,
    /// GOUER_READY_MAX_BACKLOG_AGE: how long the oldest pending row may
    /// wait; zero skips the check.
    pub max_backlog_age: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            exit_after: Duration::ZERO,
            stall: Duration::from_secs(300),
            max_backlog: 5000,
            max_backlog_age: Duration::from_secs(300),
        }
    }
}
impl Limits {
    /// Parse the four settings; a missing one keeps its default.
    pub fn parse(
        exit: Option<&str>,
        stall: Option<&str>,
        backlog: Option<&str>,
        backlog_age: Option<&str>,
    ) -> Result<Self> {
        fn number(
            name: &str,
            value: Option<&str>,
            default: i64,
            valid: impl Fn(i64) -> bool,
            rule: &str,
        ) -> Result<i64> {
            let Some(value) = value else {
                return Ok(default);
            };
            match value.trim().parse::<i64>() {
                Ok(number) if valid(number) => Ok(number),
                _ => bail!("{name} must be {rule}"),
            }
        }
        let defaults = Self::default();
        let exit = number(
            "GOUER_WATCHDOG_EXIT_SECONDS",
            exit,
            0,
            |n| n == 0 || (60..=86_400).contains(&n),
            "0 or 60..86400 seconds",
        )?;
        let stall = number(
            "GOUER_STALL_SECONDS",
            stall,
            defaults.stall.as_secs() as i64,
            |n| (60..=3600).contains(&n),
            "60..3600 seconds",
        )?;
        let backlog = number(
            "GOUER_READY_MAX_BACKLOG",
            backlog,
            defaults.max_backlog,
            |n| (0..=1_000_000).contains(&n),
            "0..1000000",
        )?;
        let backlog_age = number(
            "GOUER_READY_MAX_BACKLOG_AGE",
            backlog_age,
            defaults.max_backlog_age.as_secs() as i64,
            |n| (0..=86_400).contains(&n),
            "0..86400 seconds",
        )?;
        Ok(Self {
            exit_after: Duration::from_secs(exit as u64),
            stall: Duration::from_secs(stall as u64),
            max_backlog: backlog,
            max_backlog_age: Duration::from_secs(backlog_age as u64),
        })
    }
    pub fn from_env() -> Result<Self> {
        Self::parse(
            optional("GOUER_WATCHDOG_EXIT_SECONDS").as_deref(),
            optional("GOUER_STALL_SECONDS").as_deref(),
            optional("GOUER_READY_MAX_BACKLOG").as_deref(),
            optional("GOUER_READY_MAX_BACKLOG_AGE").as_deref(),
        )
    }
}

/// How one loop is supervised.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// A heartbeat older than this means the loop is stuck.
    pub stall_after: Duration,
    /// Restarts allowed within `window`; one more failure uses the budget up.
    pub budget: usize,
    pub window: Duration,
    /// The first restart waits this long, doubling up to `backoff_max`.
    pub backoff: Duration,
    pub backoff_max: Duration,
    /// With the budget used up: stop the service (true), or go on restarting
    /// every `backoff_max` while readiness reports the loop as failing.
    pub give_up: bool,
}
impl Policy {
    /// Five restarts in ten minutes, waiting one second doubling to thirty.
    pub fn new(stall_after: Duration, give_up: bool) -> Self {
        Self {
            stall_after,
            budget: 5,
            window: Duration::from_secs(600),
            backoff: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            give_up,
        }
    }
}

struct LoopState {
    beat: Beat,
    policy: Policy,
    restarts: u64,
    /// Failures within the policy window, oldest first.
    recent: VecDeque<Instant>,
}
impl LoopState {
    fn failing(&mut self) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|at| at.elapsed() > self.policy.window)
        {
            self.recent.pop_front();
        }
        self.recent.len() > self.policy.budget
    }
}

/// What the supervisor knows about the loops: their heartbeats, restarts and
/// whether it has given up; shared with readiness and the watchdog.
pub struct Watch {
    /// Touched by the poll loop after each successful getUpdates.
    pub polled: Beat,
    loops: Mutex<BTreeMap<&'static str, LoopState>>,
    fatal: Mutex<Option<String>>,
    db: Option<Database>,
    tenant: String,
}
impl Watch {
    /// `db` receives the runtime events (none: logs only).
    pub fn new(db: Option<Database>, tenant: &str) -> Self {
        Self {
            polled: Beat::default(),
            loops: Mutex::default(),
            fatal: Mutex::default(),
            db,
            tenant: tenant.into(),
        }
    }
    fn loops(&self) -> MutexGuard<'_, BTreeMap<&'static str, LoopState>> {
        self.loops.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Add a loop (its heartbeat starts fresh) and hand out its heartbeat.
    pub fn register(&self, name: &'static str, policy: Policy) -> Beat {
        let beat = Beat::default();
        beat.touch();
        self.loops().insert(
            name,
            LoopState {
                beat: beat.clone(),
                policy,
                restarts: 0,
                recent: VecDeque::new(),
            },
        );
        beat
    }
    pub fn restarts(&self, name: &str) -> u64 {
        self.loops().get(name).map_or(0, |l| l.restarts)
    }
    /// Loops whose heartbeat is older than their stall threshold.
    pub fn stalled(&self) -> Vec<&'static str> {
        self.loops()
            .iter()
            .filter(|(_, l)| l.beat.age().is_some_and(|age| age > l.policy.stall_after))
            .map(|(name, _)| *name)
            .collect()
    }
    /// A loop whose heartbeat is older than its stall threshold by `margin`:
    /// by then the supervisor should long have restarted it or stopped the
    /// service.
    pub fn overdue(&self, margin: Duration) -> Option<&'static str> {
        self.loops()
            .iter()
            .find(|(_, l)| {
                l.beat
                    .age()
                    .is_some_and(|age| age > l.policy.stall_after + margin)
            })
            .map(|(name, _)| *name)
    }
    /// Loops that failed more often than their budget within the window.
    pub fn failing(&self) -> Vec<&'static str> {
        self.loops()
            .iter_mut()
            .filter_map(|(name, l)| l.failing().then_some(*name))
            .collect()
    }
    /// Note a failure of `name`; true when its restart budget is used up.
    fn failed(&self, name: &str) -> bool {
        self.loops().get_mut(name).is_some_and(|l| {
            l.recent.push_back(Instant::now());
            l.failing()
        })
    }
    fn restarted(&self, name: &str) {
        if let Some(l) = self.loops().get_mut(name) {
            l.restarts += 1;
        }
    }
    /// Keep the first reason: the service is stopping because of it.
    pub fn set_fatal(&self, reason: String) {
        self.fatal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(reason);
    }
    pub fn fatal(&self) -> Option<String> {
        self.fatal.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// A runtime event in audit_log (see `record_event`).
    pub async fn record(&self, action: &str, task: &str, detail: &str) {
        if let Some(db) = &self.db {
            record_event(db, &self.tenant, action, task, detail, self.restarts(task)).await;
        }
    }
    fn summary(&self) -> (Value, u64) {
        let loops = self.loops();
        let body = loops
            .iter()
            .map(|(name, l)| {
                let age = l.beat.age();
                (
                    name.to_string(),
                    json!({
                        "age_seconds": age.map(|a| a.as_secs()),
                        "stalled": age.is_some_and(|a| a > l.policy.stall_after),
                        "restarts": l.restarts,
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        (
            Value::Object(body),
            loops.values().map(|l| l.restarts).sum(),
        )
    }
}

/// Write a runtime event to audit_log: chat 0, user 0, action `runtime_*`,
/// body {task, detail (200 characters at most), restarts, version}. A
/// failed write is only logged.
pub async fn record_event(
    db: &Database,
    tenant: &str,
    action: &str,
    task: &str,
    detail: &str,
    restarts: u64,
) {
    let body = json!({
        "task": task,
        "detail": detail.chars().take(200).collect::<String>(),
        "restarts": restarts,
        "version": env!("CARGO_PKG_VERSION"),
    });
    let scope = Scope {
        tenant: tenant.into(),
        chat: 0,
    };
    if !matches!(
        tokio::time::timeout(RECORD_TIMEOUT, db.audit(&scope, 0, action, &body)).await,
        Ok(Ok(()))
    ) {
        tracing::warn!(action, task, "runtime event not recorded");
    }
}

/// Run a loop made by `make` under supervision until `cancel`. The loop gets
/// its heartbeat and must touch it at least every `policy.stall_after`; it
/// is expected to watch the same `cancel` and finish its round on it.
/// - It panics or ends on its own: restarted after the backoff.
/// - Its heartbeat goes stale: aborted and restarted; when it does not stop
///   within ten seconds (stuck outside an await point), the service stops
///   instead, since a second copy would run beside it.
/// - It failed more often than the budget: with `give_up` the service
///   stops, otherwise it keeps restarting every `backoff_max`.
pub fn supervise<F, Fut>(
    name: &'static str,
    policy: Policy,
    watch: Arc<Watch>,
    cancel: CancellationToken,
    mut make: F,
) -> JoinHandle<()>
where
    F: FnMut(Beat) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let beat = watch.register(name, policy);
    tokio::spawn(async move {
        let check =
            (policy.stall_after / 5).clamp(Duration::from_millis(10), Duration::from_secs(5));
        let mut delay = policy.backoff;
        loop {
            beat.touch();
            let started = Instant::now();
            let mut child = tokio::spawn(make(beat.clone()));
            let (action, detail) = loop {
                tokio::select! {
                    ended = &mut child => {
                        if cancel.is_cancelled() {
                            return;
                        }
                        break match ended {
                            Err(error) if error.is_panic() => {
                                ("runtime_panic", panic_message(&*error.into_panic()))
                            }
                            Err(_) => ("runtime_restart", "aborted".to_string()),
                            Ok(()) => ("runtime_restart", "ended on its own".to_string()),
                        };
                    }
                    _ = cancel.cancelled() => {
                        // The loop watches the same token and finishes its round.
                        let _ = (&mut child).await;
                        return;
                    }
                    _ = tokio::time::sleep(check) => {
                        if beat.age().is_some_and(|age| age > policy.stall_after) {
                            child.abort();
                            if tokio::time::timeout(ABORT_WAIT, &mut child).await.is_err() {
                                let reason = format!("{name} stalled and could not be stopped");
                                tracing::error!(task = name, "background loop stalled and could not be stopped; stopping the service");
                                watch.set_fatal(reason.clone());
                                watch.record("runtime_giveup", name, &reason).await;
                                cancel.cancel();
                                return;
                            }
                            break (
                                "runtime_stall",
                                format!("no heartbeat for {}ms", policy.stall_after.as_millis()),
                            );
                        }
                    }
                }
            };
            tracing::error!(task = name, event = action, detail = %detail, "background loop failed");
            let exhausted = watch.failed(name);
            if exhausted && policy.give_up {
                watch.record(action, name, &detail).await;
                let reason = format!(
                    "{name} failed more than {} times within {}s",
                    policy.budget,
                    policy.window.as_secs()
                );
                tracing::error!(task = name, "restart budget used up; stopping the service");
                watch.set_fatal(reason.clone());
                watch.record("runtime_giveup", name, &reason).await;
                cancel.cancel();
                return;
            }
            watch.restarted(name);
            watch.record(action, name, &detail).await;
            // A loop that ran a good while before failing starts the backoff over.
            if started.elapsed() >= policy.backoff_max {
                delay = policy.backoff;
            }
            let wait = if exhausted { policy.backoff_max } else { delay };
            delay = (delay * 2).min(policy.backoff_max);
            tracing::warn!(
                task = name,
                restarts = watch.restarts(name),
                wait_ms = wait.as_millis() as u64,
                "restarting background loop"
            );
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
            }
        }
    })
}

/// The last line of defence, on a thread of its own outside the async
/// runtime: when code stuck outside an await point holds every worker
/// thread, neither the supervisor nor the shutdown can run, and this ends the
/// process instead (the bot lease then expires on its own).
pub fn last_resort(watch: Arc<Watch>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("last-resort".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                if let Some(name) = watch.overdue(ABORT_WAIT + LAST_RESORT_MARGIN) {
                    tracing::error!(
                        task = name,
                        "background loop stuck and the supervisor did not act; exiting"
                    );
                    std::process::exit(1);
                }
            }
        })
        .map(|_| ())
}

/// The readiness answer: `body` is the /readyz JSON, and
/// `restartable_failure` says whether a process restart could help (a stuck
/// or failing loop, a supervisor that gave up, an inbox backlog), as opposed
/// to an unreachable database or platform, where it cannot.
pub struct Readiness {
    pub ready: bool,
    pub restartable_failure: bool,
    pub reasons: Vec<String>,
    pub body: Value,
}

/// Ready: the database answers, a poll succeeded within two minutes (polling
/// mode only; standby is never ready by design), no loop is stuck or failing,
/// the supervisor has not given up, and the inbox backlog is within limits.
/// The body keeps ready/database/polling/mode (the upgrade checks them) and
/// adds loops, backlog, restarts and reasons.
pub async fn readiness(
    db: &Database,
    tenant: &str,
    mode: Mode,
    watch: &Watch,
    limits: &Limits,
) -> Readiness {
    let database = matches!(
        tokio::time::timeout(CHECK_TIMEOUT, db.health()).await,
        Ok(Ok(()))
    );
    let polling = mode == Mode::Polling && watch.polled.age().is_some_and(|age| age < POLL_FRESH);
    let mut reasons = vec![];
    if !database {
        reasons.push("database unavailable".to_string());
    }
    if mode != Mode::Polling {
        reasons.push("standby mode".into());
    } else if !polling {
        reasons.push(format!("no successful poll in {}s", POLL_FRESH.as_secs()));
    }
    let mut restartable: Vec<String> = watch
        .stalled()
        .into_iter()
        .map(|name| format!("{name} stalled"))
        .collect();
    restartable.extend(
        watch
            .failing()
            .into_iter()
            .map(|name| format!("{name} keeps failing")),
    );
    if let Some(reason) = watch.fatal() {
        restartable.push(format!("supervisor gave up: {reason}"));
    }
    let (pending, oldest) = if database {
        match tokio::time::timeout(CHECK_TIMEOUT, db.inbox_backlog(tenant)).await {
            Ok(Ok(backlog)) => backlog,
            _ => (0, None),
        }
    } else {
        (0, None)
    };
    let oldest_seconds = oldest.map_or(0, |ms| ((now_millis() - ms) / 1000).max(0));
    if limits.max_backlog > 0 && pending > limits.max_backlog {
        restartable.push(format!(
            "inbox backlog: {pending} pending (limit {})",
            limits.max_backlog
        ));
    }
    let max_age = limits.max_backlog_age.as_secs() as i64;
    if max_age > 0 && oldest_seconds > max_age {
        restartable.push(format!(
            "oldest pending update waited {oldest_seconds}s (limit {max_age}s)"
        ));
    }
    let restartable_failure = !restartable.is_empty();
    let ready = database && polling && !restartable_failure;
    reasons.extend(restartable);
    let (loops, restarts) = watch.summary();
    let body = json!({
        "ready": ready,
        "database": database,
        "polling": polling,
        "mode": if mode == Mode::Polling { "polling" } else { "standby" },
        "loops": loops,
        "backlog": {"pending": pending, "oldest_seconds": oldest_seconds},
        "restarts": restarts,
        "reasons": reasons,
    });
    Readiness {
        ready,
        restartable_failure,
        reasons,
        body,
    }
}

/// The self-exit clock: counts how long a restartable failure has lasted
/// without a break.
#[derive(Debug, Default)]
pub struct WatchdogState {
    failing_since: Option<i64>,
}
impl WatchdogState {
    /// One evaluation at `now_s`. Returns why the process should exit once a
    /// restartable failure has lasted `exit_after` seconds; being ready, or
    /// failing only for reasons a restart cannot fix, starts the count over.
    /// `exit_after` zero never exits.
    pub fn step(
        &mut self,
        ready: bool,
        restartable: bool,
        now_s: i64,
        exit_after: i64,
    ) -> Option<String> {
        if ready || !restartable {
            self.failing_since = None;
            return None;
        }
        let since = *self.failing_since.get_or_insert(now_s);
        (exit_after > 0 && now_s - since >= exit_after)
            .then(|| format!("not ready for {}s", now_s - since))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseVerdict {
    Renewed,
    /// A database error: try again shortly, the lease still holds.
    Retry,
    /// Another process holds it, or renewing kept failing too long.
    Lost,
}
/// Judge one renewal attempt, `secs_since_renewal` after the last success.
pub fn lease_verdict(result: &Result<bool>, secs_since_renewal: i64) -> LeaseVerdict {
    match result {
        Ok(true) => LeaseVerdict::Renewed,
        Ok(false) => LeaseVerdict::Lost,
        Err(_) if secs_since_renewal < LEASE_GRACE_SECONDS => LeaseVerdict::Retry,
        Err(_) => LeaseVerdict::Lost,
    }
}

/// A panic's message, 200 characters at most.
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    let message = if let Some(text) = payload.downcast_ref::<&'static str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic without a message".into()
    };
    message.chars().take(200).collect()
}
