//! The buyers' own bots, running (A3 part 2, 10-06): beside the deployment's
//! bot, in the same process, each as its own tenant with its own loops
//! (`runtime::spawn_loops`), lease, watch and stop. One round every
//! `ROUND`: start the clones that should run (state active, their buyer an
//! owner account or within a paid term), stop the ones that should not
//! (stopped or removed by their buyer, the term ended, another token sent),
//! and look at the ones that stopped themselves (Telegram refused the
//! token, or it is polled elsewhere). The buyer hears of a clone stopped
//! for its term or its token through the main bot.
use crate::{
    access::ScopedApi,
    bot::{api::Telegram, engine::Engine, lang},
    db::now,
    model::Effect,
    payments::clones::{self, Checked, Clone as Kept},
    runtime::{Loops, spawn_loops},
    supervisor::{Beat, Limits, Watch},
};
use anyhow::Result;
use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// The tenants that run here as clones (never taken out: once a clone,
/// always one). What belongs to the deployment's own bot alone asks this:
/// 入群驗證's WebApp page is opened through the main bot's Mini App and
/// signed with its token, so a clone has no such mode.
static HOSTED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);
pub fn hosts(tenant: &str) -> bool {
    HOSTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(tenant)
}
/// The deployment's WebApp verification page can be opened by `tenant`'s bot.
pub fn webapp_available(tenant: &str) -> bool {
    crate::moderation::webapp::available() && !hosts(tenant)
}

/// One round this often.
pub const ROUND: Duration = Duration::from_secs(15);
/// The manager's heartbeat threshold: a round stops clones one at a time,
/// each given `STOP_WAIT`.
pub const STALL: Duration = Duration::from_secs(600);
/// How long a clone's loops get to finish their round when it is stopped.
const STOP_WAIT: Duration = Duration::from_secs(30);
/// A clone that cannot run for something only its buyer can mend (polled
/// elsewhere, a webhook, an unreadable token) is tried again this often.
const RETRY_SECONDS: i64 = 300;

/// A clone that runs.
pub struct Running {
    /// The sealed token it was started with: another one restarts it.
    sealed: String,
    cancel: CancellationToken,
    loops: Loops,
    lease: (String, String),
}
/// The clones that run, kept outside the manager's loop: restarted, it
/// still knows them.
pub type Hosted = Arc<tokio::sync::Mutex<State>>;
#[derive(Default)]
pub struct State {
    running: HashMap<String, Running>,
    /// Clone → (the sealed token it could not start with, not before).
    retry: HashMap<String, (String, i64)>,
}
impl State {
    /// Whether the clone `id` runs here now.
    pub fn runs(&self, id: &str) -> bool {
        self.running.contains_key(id)
    }
}

pub async fn run(
    main: Engine,
    limits: Limits,
    hosted: Hosted,
    beat: Beat,
    cancel: CancellationToken,
) {
    while !cancel.is_cancelled() {
        beat.touch();
        let mut state = hosted.lock().await;
        if let Err(error) = round(&main, limits, &mut state, &beat, &cancel, now()).await {
            tracing::warn!(error = %format!("{error:#}"), "clone round failed; will retry");
        }
        drop(state);
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(ROUND) => {}
        }
    }
    // The service stops: the clones' loops watch the same stop and finish
    // their rounds; give their leases up for the next process.
    let mut state = hosted.lock().await;
    let all: Vec<Running> = state.running.drain().map(|(_, running)| running).collect();
    futures_util::future::join_all(all.into_iter().map(|running| stop(&main, running))).await;
}

/// One round (public for tests, which drive it without the loop).
pub async fn round(
    main: &Engine,
    limits: Limits,
    state: &mut State,
    beat: &Beat,
    cancel: &CancellationToken,
    at: i64,
) -> Result<()> {
    let mut wanted: HashMap<String, Kept> = HashMap::new();
    for clone in clones::all(&main.db).await? {
        let entitled = clones::entitled(&main.db, &main.tenant, clone.owner, at).await?;
        match clone.state.as_str() {
            clones::ACTIVE if entitled => {
                wanted.insert(clone.id.clone(), clone);
            }
            clones::ACTIVE => {
                if clones::set_state(&main.db, &clone.id, &[clones::ACTIVE], clones::EXPIRED)
                    .await?
                {
                    tracing::info!(clone = %clone.id, "clone term ended; stopping");
                    tell(main, &clone, "expired", at).await;
                }
            }
            clones::EXPIRED if entitled => {
                if clones::set_state(&main.db, &clone.id, &[clones::EXPIRED], clones::ACTIVE)
                    .await?
                {
                    tracing::info!(clone = %clone.id, "clone term renewed; starting");
                    wanted.insert(clone.id.clone(), clone);
                }
            }
            _ => {}
        }
    }
    // Stop what should not run, runs on another token, or stopped itself.
    for id in state.running.keys().cloned().collect::<Vec<_>>() {
        let Some(running) = state.running.get(&id) else {
            continue;
        };
        let ended = running.cancel.is_cancelled();
        let keep = wanted
            .get(&id)
            .is_some_and(|clone| clone.sealed == running.sealed);
        if keep && !ended {
            continue;
        }
        let Some(running) = state.running.remove(&id) else {
            continue;
        };
        let (refused, sealed) = (
            running.loops.refused.load(Ordering::Relaxed),
            running.sealed.clone(),
        );
        stop(main, running).await;
        beat.touch();
        tracing::info!(clone = %id, ended, refused, "clone stopped");
        if !(ended && keep) {
            continue;
        }
        // It stopped itself while it should run.
        let Some(clone) = wanted.get(&id) else {
            continue;
        };
        match refused {
            401 => reject(main, clone, at).await?,
            409 => {
                problem(main, &id, "conflict").await?;
                state.retry.insert(id, (sealed, at + RETRY_SECONDS));
            }
            // Its lease lost or a loop that could not be stopped: started
            // again on a later round, once the lease has run out.
            _ => {}
        }
    }
    for (id, clone) in &wanted {
        if cancel.is_cancelled() {
            break;
        }
        if state.running.contains_key(id) {
            continue;
        }
        if state
            .retry
            .get(id)
            .is_some_and(|(sealed, not_before)| *sealed == clone.sealed && at < *not_before)
        {
            continue;
        }
        // Another round may have changed it meanwhile (rejected above).
        if clones::get(&main.db, id)
            .await?
            .is_none_or(|now| now.state != clones::ACTIVE || now.sealed != clone.sealed)
        {
            continue;
        }
        beat.touch();
        match start(main, limits, clone, cancel).await {
            Ok(Started::Running(running)) => {
                state.retry.remove(id);
                state.running.insert(id.clone(), running);
            }
            Ok(Started::Later) => {}
            Ok(Started::Refused) => reject(main, clone, at).await?,
            Ok(Started::Blocked(why)) => {
                problem(main, id, why).await?;
                state
                    .retry
                    .insert(id.clone(), (clone.sealed.clone(), at + RETRY_SECONDS));
            }
            Err(error) => {
                tracing::warn!(clone = %id, error = %format!("{error:#}"), "clone not started; will retry");
            }
        }
    }
    state.retry.retain(|id, _| wanted.contains_key(id));
    Ok(())
}

enum Started {
    Running(Running),
    /// Not now (Telegram not reached, the lease still held): the next round.
    Later,
    /// Telegram refuses the token.
    Refused,
    /// Something its buyer must mend (`Meta::problem`).
    Blocked(&'static str),
}
async fn start(
    main: &Engine,
    limits: Limits,
    clone: &Kept,
    cancel: &CancellationToken,
) -> Result<Started> {
    let Ok(token) = main.ai.open(&clones::seal_name(&clone.id), &clone.sealed) else {
        tracing::error!(clone = %clone.id, "clone token cannot be opened (ENCRYPTION_KEY changed?)");
        return Ok(Started::Blocked("unreadable"));
    };
    let api = Telegram::new(clones::api_base(), &token)?;
    let (bot_id, username, name) = match clones::check_api(&api).await {
        Checked::Bot { id, username, name } => (id, username, name),
        Checked::Refused => return Ok(Started::Refused),
        Checked::Webhook => return Ok(Started::Blocked("webhook")),
        Checked::Unreachable => return Ok(Started::Later),
    };
    if clones::id_of(bot_id) != clone.id {
        return Ok(Started::Refused);
    }
    crate::ingress::bind_bot(&main.db, &clone.id, bot_id).await?;
    let lease = (
        format!("telegram:{bot_id}"),
        uuid::Uuid::new_v4().to_string(),
    );
    if !main.db.acquire_lease(&lease.0, &lease.1, now(), 90).await? {
        return Ok(Started::Later);
    }
    let engine = Engine {
        db: main.db.clone(),
        api: Arc::new(ScopedApi::new(
            Arc::new(api),
            main.db.clone(),
            clone.id.clone(),
            main.access.clone(),
        )),
        tenant: clone.id.clone(),
        bot_id,
        username: username.clone(),
        access: main.access.clone(),
        // The number lookup service is the owners' own account: not lent to
        // clones (their cards show no number).
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: main.ai.clone(),
    };
    clones::put_meta(
        &main.db,
        &clone.id,
        &clones::Meta {
            username,
            name,
            problem: String::new(),
            main: main.tenant.clone(),
        },
    )
    .await?;
    // 授權名單 (10-10): the clone's own list, started once from what its
    // buyer had listed group by group (`operators::seed`).
    if let Err(error) = crate::bot::operators::seed(&main.db, &clone.id).await {
        tracing::error!(clone = %clone.id, error = %error, "authorized list not started");
    }
    // The command menus; best effort. The buyer's own chat lists what is
    // theirs on their bot (/ai since 09-30, /admins since 10-10), 原委者's
    // /ads; Telegram takes a menu only once its reader has opened the
    // clone, so it lands on a later start.
    let menu_engine = engine.clone();
    tokio::spawn(async move {
        crate::bot::groupcmds::register_default_commands(&menu_engine).await;
        crate::bot::ads::register_owner_commands(&menu_engine).await;
    });
    HOSTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(clone.id.clone());
    let stop = cancel.child_token();
    let loops = spawn_loops(
        engine,
        Arc::new(Watch::new(Some(main.db.clone()), &clone.id)),
        stop.clone(),
        limits,
        false,
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        false,
    );
    tracing::info!(clone = %clone.id, bot_id, "clone started");
    Ok(Started::Running(Running {
        sealed: clone.sealed.clone(),
        cancel: stop,
        loops,
        lease,
    }))
}
/// Stop a clone's loops and give its lease up.
async fn stop(main: &Engine, mut running: Running) {
    running.cancel.cancel();
    let tasks = std::mem::take(&mut running.loops.tasks);
    if tokio::time::timeout(STOP_WAIT, futures_util::future::join_all(tasks))
        .await
        .is_err()
    {
        tracing::warn!(lease = %running.lease.0, "clone loops did not stop in time; its lease expires on its own");
        return;
    }
    if !matches!(
        tokio::time::timeout(
            Duration::from_secs(5),
            main.db.release_lease(&running.lease.0, &running.lease.1)
        )
        .await,
        Ok(Ok(()))
    ) {
        tracing::warn!(lease = %running.lease.0, "clone lease not released; it expires on its own");
    }
}
/// Telegram refuses the clone's token: it waits for another, and its buyer
/// is told.
async fn reject(main: &Engine, clone: &Kept, at: i64) -> Result<()> {
    if clones::set_state(&main.db, &clone.id, &[clones::ACTIVE], clones::REJECTED).await? {
        tracing::warn!(clone = %clone.id, "clone token refused by Telegram");
        tell(main, clone, "rejected", at).await;
    }
    Ok(())
}
/// Note why a clone that should run does not (the page shows it).
async fn problem(main: &Engine, id: &str, why: &str) -> Result<()> {
    let mut meta = clones::meta(&main.db, id).await?;
    if meta.problem != why {
        tracing::warn!(clone = %id, why, "clone cannot run");
        meta.problem = why.into();
        clones::put_meta(&main.db, id, &meta).await?;
    }
    Ok(())
}
/// Tell the buyer through the main bot, in their language there; best effort.
async fn tell(main: &Engine, clone: &Kept, what: &str, at: i64) {
    let result: Result<()> = async {
        let (language, _) = main.db.preferences(&main.tenant, clone.owner).await?;
        let meta = clones::meta(&main.db, &clone.id).await?;
        let name = if meta.username.is_empty() {
            clone.id.clone()
        } else {
            format!("@{}", meta.username)
        };
        let text = match what {
            "expired" => lang::choose(
                &language,
                "⌛ 你的克隆機器人 {name} 已到期，已停止運行。到主選單「克隆機器人」續費後會自動恢復，設定都還在。",
                "⌛ 你的克隆机器人 {name} 已到期，已停止运行。到主菜单「克隆机器人」续费后会自动恢复，设置都还在。",
                "⌛ Your clone {name} reached the end of its term and stopped. Renew it from the main menu's clone entry and it resumes, settings kept.",
            ),
            _ => lang::choose(
                &language,
                "⚠️ 你的克隆機器人 {name} 的 token 已失效（被撤銷或機器人已刪除），已停止運行。到主選單「克隆機器人」按「更換 token」交一個新的。",
                "⚠️ 你的克隆机器人 {name} 的 token 已失效（被撤销或机器人已删除），已停止运行。到主菜单「克隆机器人」点「更换 token」交一个新的。",
                "⚠️ Telegram refuses your clone {name}'s token (revoked, or the bot deleted); it stopped. Send a new one from the main menu's clone entry.",
            ),
        }
        .replace("{name}", &name);
        main.db
            .enqueue(
                &format!("{}:clonenote:{}:{what}:{at}", main.tenant, clone.id),
                &main.scope(clone.owner),
                "telegram",
                &serde_json::to_value(Effect::message(clone.owner, text))?,
                at,
            )
            .await?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(clone = %clone.id, error = %format!("{error:#}"), "clone notice not queued");
    }
}
