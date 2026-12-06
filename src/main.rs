use anyhow::Result;
use clap::{Parser, Subcommand};
use gouer::{config::Config, db::Database, runtime};

#[derive(Parser)]
#[command(version, about = "Modular group management service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Serve,
    Migrate,
    CheckConfig,
    /// Container health check: readiness in polling mode, liveness in
    /// standby; exits with 1 when the service does not answer healthy.
    Probe,
    /// Preserve pending events and print group IDs; never process or send messages.
    CaptureUpdates {
        #[arg(long, default_value_t = 20)]
        max_batches: usize,
    },
    /// Retry only a previously recorded group migration; never overwrite conflicts.
    RetryMigration {
        #[arg(long, allow_hyphen_values = true)]
        old_chat: i64,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // The service: as many worker threads as the machine offers, no fixed
    // count (09-28: use it, don't waste it, set no default). With a single
    // one, code stuck outside an await point holds it and the supervisor
    // cannot act; the last-resort thread (supervisor::last_resort, outside
    // the runtime) then ends the process (R73). The short commands (the
    // health probe every 15 seconds among them) run on this thread alone, so
    // they never take a pool's worth of the container's process limit.
    let mut runtime = match cli.command {
        Command::Serve => tokio::runtime::Builder::new_multi_thread(),
        _ => tokio::runtime::Builder::new_current_thread(),
    };
    runtime.enable_all().build()?.block_on(run(cli))
}
async fn run(cli: Cli) -> Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "gouer=info".into()),
        )
        .init();
    // A panic anywhere (a supervised loop, an update, a job) reaches the
    // JSON log with where it happened, not only standard error.
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        tracing::error!(
            panic = %gouer::supervisor::panic_message(info.payload()),
            location = %location,
            "panic"
        );
    }));
    let config = Config::from_env()?;
    match cli.command {
        // Exit at once when the service stopped for a restart: the runtime
        // would otherwise wait on a loop stuck outside an await point.
        Command::Serve => {
            if let Err(error) = runtime::serve(config).await {
                tracing::error!(error = %format!("{error:#}"), "service stopped");
                std::process::exit(1);
            }
        }
        Command::Probe => match runtime::probe(&config).await {
            Ok(true) => println!("healthy"),
            Ok(false) => {
                println!("not ready");
                std::process::exit(1);
            }
            Err(error) => {
                println!("no answer: {error}");
                std::process::exit(1);
            }
        },
        Command::Migrate => {
            let db = Database::connect(&config.database_url).await?;
            db.migrate().await?;
            println!("Schema is current.");
        }
        Command::CaptureUpdates { max_batches } => {
            let api = gouer::bot::api::Telegram::new(
                &config.telegram_api,
                config
                    .bot_token
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("BOT_TOKEN required"))?,
            )?;
            let db = Database::connect(&config.database_url).await?;
            db.migrate().await?;
            let summary =
                gouer::ingress::capture(&db, &api, &config.tenant_id, max_batches).await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
            db.pool.close().await;
        }
        Command::RetryMigration { old_chat } => {
            use gouer::bot::api::BotApi;
            use std::sync::Arc;
            let api = Arc::new(gouer::bot::api::Telegram::new(
                &config.telegram_api,
                config
                    .bot_token
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("BOT_TOKEN required"))?,
            )?);
            let identity = api.call("getMe", serde_json::json!({})).await?;
            let bot_id = identity["id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid bot identity"))?;
            let db = Database::connect(&config.database_url).await?;
            db.migrate().await?;
            gouer::ingress::bind_bot(&db, &config.tenant_id, bot_id).await?;
            let lease = format!("telegram:{bot_id}");
            let owner = uuid::Uuid::new_v4().to_string();
            anyhow::ensure!(
                db.acquire_lease(&lease, &owner, gouer::db::now(), 300)
                    .await?,
                "stop the running bot before retrying a migration"
            );
            let engine = gouer::bot::engine::Engine {
                db: db.clone(),
                api: Arc::new(gouer::access::ScopedApi::new(
                    api,
                    db.clone(),
                    config.tenant_id.clone(),
                    config.access.clone(),
                )),
                tenant: config.tenant_id,
                bot_id,
                username: identity["username"].as_str().unwrap_or("").into(),
                access: config.access,
                identity: config.identity,
                gate: Arc::default(),
                lookups: Arc::default(),
                ai: config.ai,
            };
            // End before the exclusive lease expires, including slow API/DB calls.
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(240),
                gouer::content::migration::retry(&engine, old_chat, gouer::db::now()),
            )
            .await;
            let released =
                sqlx::query(&db.sql("UPDATE leases SET expires_at=0 WHERE name=? AND owner=?"))
                    .bind(lease)
                    .bind(owner)
                    .execute(&db.pool)
                    .await;
            let (state, reason) = result??;
            released?;
            println!("{}", serde_json::json!({"state":state,"reason":reason}));
            db.pool.close().await;
        }
        Command::CheckConfig => println!(
            "Configuration valid; tenant={}; mode={:?}; bot_token_present={}; encryption_key_present={}",
            config.tenant_id,
            config.mode,
            config.bot_token.is_some(),
            config.encryption_key.is_some()
        ),
    }
    Ok(())
}
