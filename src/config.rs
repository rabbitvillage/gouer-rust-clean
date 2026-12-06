use anyhow::{Context, Result, bail};
use std::{env, net::SocketAddr};

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub bot_token: Option<String>,
    pub tenant_id: String,
    pub bind: SocketAddr,
    pub telegram_api: String,
    pub mode: Mode,
    pub encryption_key: Option<String>,
    pub access: crate::access::Access,
    pub identity: Option<crate::moderation::identity::IdentityClient>,
    /// The AI service: the owners fill in its address and key with /ai; the
    /// key is sealed with ENCRYPTION_KEY.
    pub ai: std::sync::Arc<crate::moderation::ai::Service>,
    /// Self-exit and readiness limits of the background-loop watchdog (R73).
    pub watchdog: crate::supervisor::Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Standby,
    Polling,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let database_url = env::var("DATABASE_URL").context("DATABASE_URL is required")?;
        if !database_url.starts_with("postgres://")
            && !database_url.starts_with("postgresql://")
            && !database_url.starts_with("sqlite:")
        {
            bail!("DATABASE_URL must use postgres or sqlite");
        }
        let mode = match env::var("GOUER_MODE")
            .unwrap_or_else(|_| "standby".into())
            .as_str()
        {
            "standby" => Mode::Standby,
            "polling" => Mode::Polling,
            _ => bail!("GOUER_MODE must be standby or polling"),
        };
        let bot_token = optional("BOT_TOKEN");
        if mode == Mode::Polling && bot_token.is_none() {
            bail!("polling mode requires BOT_TOKEN");
        }
        if let Some(token) = &bot_token {
            let (id, secret) = token.split_once(':').context("invalid BOT_TOKEN format")?;
            if id.parse::<u64>().is_err()
                || secret.len() < 20
                || !secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                bail!("invalid BOT_TOKEN format");
            }
        }
        let tenant_id = env::var("TENANT_ID").unwrap_or_else(|_| "main".into());
        if tenant_id.is_empty()
            || tenant_id.len() > 48
            || !tenant_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            bail!("TENANT_ID must be 1..48 ASCII letters, digits, underscore or hyphen");
        }
        let bind = env::var("HEALTH_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".into())
            .parse()
            .context("invalid HEALTH_BIND")?;
        let telegram_api =
            env::var("TELEGRAM_API_BASE").unwrap_or_else(|_| "https://api.telegram.org".into());
        let endpoint = url::Url::parse(&telegram_api).context("invalid TELEGRAM_API_BASE")?;
        let loopback = matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
        if endpoint.scheme() != "https" && !(endpoint.scheme() == "http" && loopback) {
            bail!("Telegram API requires HTTPS except loopback tests");
        }
        if !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            bail!("Telegram API URL may not contain credentials, query or fragment");
        }
        let access = crate::access::Access::parse(
            &env::var("GOUER_ACCESS").unwrap_or_else(|_| "restricted".into()),
            &env::var("GOUER_ALLOWED_CHATS").unwrap_or_default(),
            &env::var("GOUER_ALLOWED_USERS").unwrap_or_default(),
        )?;
        if mode == Mode::Polling {
            access.validate_polling()?;
        }
        let identity_url = optional("IDENTITY_API_BASE");
        let identity_token = optional("IDENTITY_API_TOKEN");
        if identity_url.is_none() && identity_token.is_some() {
            bail!("IDENTITY_API_TOKEN requires IDENTITY_API_BASE");
        }
        let identity = identity_url
            .as_deref()
            .map(|url| {
                crate::moderation::identity::IdentityClient::new(url, identity_token.as_deref())
            })
            .transpose()?;
        Ok(Self {
            database_url,
            bot_token,
            tenant_id,
            bind,
            telegram_api: telegram_api.trim_end_matches('/').into(),
            mode,
            encryption_key: optional("ENCRYPTION_KEY"),
            access,
            identity,
            ai: std::sync::Arc::new(crate::moderation::ai::Service::from_encryption_key(
                optional("ENCRYPTION_KEY").as_deref(),
            )?),
            watchdog: crate::supervisor::Limits::from_env()?,
        })
    }
}

pub fn optional(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}
