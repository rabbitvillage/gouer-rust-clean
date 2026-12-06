//! Adapter for the original external account service. No full identity data is
//! persisted; only a member's visible phone number is kept, for cards (member_phones).
use crate::model::User;
use reqwest::{
    Client,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error("identity lookup input is invalid")]
    Input,
    #[error("identity service unavailable")]
    Unavailable,
    #[error("identity service returned an invalid response")]
    Invalid,
    #[error("identity service returned a different user")]
    Mismatch,
}
impl LookupError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Input => "invalid_input",
            Self::Unavailable => "unavailable",
            Self::Invalid => "invalid_response",
            Self::Mismatch => "identity_mismatch",
        }
    }
}
#[derive(Clone)]
pub struct IdentityClient {
    client: Client,
    endpoint: url::Url,
    slots: Arc<Semaphore>,
}
impl IdentityClient {
    pub fn new(base: &str, token: Option<&str>) -> anyhow::Result<Self> {
        let mut endpoint =
            url::Url::parse(base).map_err(|_| anyhow::anyhow!("invalid identity service URL"))?;
        let loopback = matches!(
            endpoint.host_str(),
            Some("127.0.0.1" | "[::1]" | "localhost")
        );
        // Plain HTTP is allowed anywhere since 09-26 (testing: the original
        // service spoke plain HTTP); it is logged, as what it returns travels
        // unencrypted.
        anyhow::ensure!(
            matches!(endpoint.scheme(), "https" | "http")
                && endpoint.host_str().is_some()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && matches!(endpoint.path(), "" | "/"),
            "identity service requires an HTTP(S) bare origin without credentials"
        );
        if endpoint.scheme() == "http" && !loopback {
            tracing::warn!(
                "identity service over plain HTTP: lookups and phone numbers travel unencrypted"
            );
        }
        endpoint.set_path("/getuserfull");
        let mut headers = HeaderMap::new();
        if let Some(token) = token {
            anyhow::ensure!(
                !token.trim().is_empty(),
                "empty identity service credential"
            );
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| anyhow::anyhow!("invalid identity service credential"))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .default_headers(headers)
            .build()?;
        Ok(Self {
            client,
            endpoint,
            slots: Arc::new(Semaphore::new(2)),
        })
    }
    pub async fn full(&self, user: &User) -> Result<Value, LookupError> {
        self.full_in(user, None).await
    }
    /// Look a member up by @username or, without one, by user id (09-26: many
    /// members have no username); `chat` is a group they are in, where the
    /// service can find a member it has not seen yet.
    pub async fn full_in(&self, user: &User, chat: Option<i64>) -> Result<Value, LookupError> {
        if user.id <= 0
            || !(user.username.is_empty()
                || ((4..=32).contains(&user.username.len())
                    && user
                        .username
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')))
        {
            return Err(LookupError::Input);
        }
        tokio::time::timeout(Duration::from_secs(6), self.fetch(user, chat))
            .await
            .map_err(|_| LookupError::Unavailable)?
    }
    /// Who an @username belongs to (09-26: an @mention of a member the bot
    /// has not seen post yet): their user id, from the service.
    pub async fn find(&self, username: &str) -> Result<i64, LookupError> {
        if !((4..=32).contains(&username.len())
            && username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Err(LookupError::Input);
        }
        let info = tokio::time::timeout(
            Duration::from_secs(6),
            self.request(vec![("username", username.to_owned())]),
        )
        .await
        .map_err(|_| LookupError::Unavailable)??;
        let found = info
            .get("user_id")
            .or_else(|| info.get("id"))
            .and_then(id)
            .filter(|id| *id > 0)
            .ok_or(LookupError::Invalid)?;
        validate(&info, found)?;
        Ok(found)
    }
    async fn fetch(&self, user: &User, chat: Option<i64>) -> Result<Value, LookupError> {
        let mut query = if user.username.is_empty() {
            vec![("user_id", user.id.to_string())]
        } else {
            vec![("username", user.username.clone())]
        };
        if let Some(chat) = chat {
            query.push(("chat_id", chat.to_string()));
        }
        let info = self.request(query).await?;
        validate(&info, user.id)?;
        Ok(info)
    }
    async fn request(&self, query: Vec<(&str, String)>) -> Result<Value, LookupError> {
        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|_| LookupError::Unavailable)?;
        let mut response = self
            .client
            .get(self.endpoint.clone())
            .query(&query)
            .send()
            .await
            .map_err(|_| LookupError::Unavailable)?;
        if !response.status().is_success() {
            return Err(LookupError::Unavailable);
        }
        const LIMIT: usize = 64 * 1024;
        if response.content_length().is_some_and(|n| n > LIMIT as u64) {
            return Err(LookupError::Invalid);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| LookupError::Unavailable)?
        {
            if bytes.len().saturating_add(chunk.len()) > LIMIT {
                return Err(LookupError::Invalid);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| LookupError::Invalid)
    }
}
fn id(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        value
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
    })
}
fn validate(info: &Value, expected: i64) -> Result<(), LookupError> {
    if !info.is_object() {
        return Err(LookupError::Invalid);
    }
    let primary = info
        .get("user_id")
        .or_else(|| info.get("id"))
        .ok_or(LookupError::Invalid)?;
    if id(primary) != Some(expected) || info.get("id").is_some_and(|v| id(v) != Some(expected)) {
        return Err(LookupError::Mismatch);
    }
    if info
        .get("phone")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| s.len() > 64))
    {
        return Err(LookupError::Invalid);
    }
    for key in ["usernames", "gifts"] {
        if let Some(value) = info.get(key) {
            if value.is_null() {
                continue;
            }
            let list = value.as_array().ok_or(LookupError::Invalid)?;
            if list.len() > 100
                || list
                    .iter()
                    .any(|v| !v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 256))
            {
                return Err(LookupError::Invalid);
            }
            if key == "usernames"
                && list.iter().any(|v| {
                    !v.as_str().is_some_and(|s| {
                        (4..=32).contains(&s.len())
                            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                })
            {
                return Err(LookupError::Invalid);
            }
        }
    }
    Ok(())
}
