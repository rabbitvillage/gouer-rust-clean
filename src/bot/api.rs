use async_trait::async_trait;
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, Clone, thiserror::Error)]
pub enum ApiError {
    #[error("request outside configured deployment scope")]
    ScopeDenied,
    #[error("platform request transport failed; outcome may be uncertain")]
    Transport,
    #[error("platform rejected request with code {code}")]
    Rejected { code: i64, retry_after: Option<u64> },
    #[error("invalid platform response")]
    InvalidResponse,
}
/// A failed call with the platform's own words, where it gave any.
pub type Said = (ApiError, Option<String>);
/// The most of the platform's words kept: they go into a log line and an
/// alert, never a whole page.
const SAID_CHARS: usize = 120;

impl ApiError {
    /// The request will not be carried out however often it is asked: the
    /// platform said no (a 4xx other than the rate limit: an unknown chat,
    /// a chat the bot is not in or does not administer), or the deployment's
    /// scope did. A rate limit, a server fault and a failed connection are
    /// not that: the same request may be answered the next time.
    pub fn refused(&self) -> bool {
        match self {
            Self::ScopeDenied => true,
            Self::Rejected { code, .. } => (400..500).contains(code) && *code != 429,
            Self::Transport | Self::InvalidResponse => false,
        }
    }
}

#[async_trait]
pub trait BotApi: Send + Sync {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError>;
    /// Fetch an uploaded file's bytes (bounded). Fakes may leave the default.
    async fn download(&self, _file_id: &str, _max_size: usize) -> Result<Vec<u8>, ApiError> {
        Err(ApiError::InvalidResponse)
    }
    /// `call`, keeping the platform's own words when it refuses (its
    /// `description`, e.g. `Bad Request: ADMINS_TOO_MUCH`): for the few
    /// places that tell the person why (設我為管理員, 11-15). Fakes and
    /// wrappers that do not pass it on leave the words out.
    async fn call_said(&self, method: &str, body: Value) -> Result<Value, Said> {
        self.call(method, body).await.map_err(|error| (error, None))
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        filename: &str,
        body: Value,
    ) -> Result<Value, ApiError>;
    /// Whether `message` is there in `chat`, shown to this bot or not
    /// (訪客機器人補刪 10-06); `None` when the platform does not say. Asked
    /// by clearing this bot's reaction to it, of which there is none: nothing
    /// changes. Fakes answer by the call's outcome: done, it is there;
    /// refused, it is not.
    async fn message_exists(&self, chat: i64, message: i64) -> Option<bool> {
        match self
            .call("setMessageReaction", exists_body(chat, message))
            .await
        {
            Ok(_) => Some(true),
            Err(error) if error.refused() => Some(false),
            Err(_) => None,
        }
    }
}
fn exists_body(chat: i64, message: i64) -> Value {
    json!({"chat_id":chat,"message_id":message,"reaction":[]})
}
/// What the platform's answer to `message_exists` means. It refuses the
/// request either way (tried on the owner's host, 10-06): `REACTION_EMPTY`
/// (or another word about the reaction) for a message that is there, shown
/// to the bot or from before it joined; `message to react not found` for a
/// number not in use or deleted. Anything else is no answer.
pub fn exists_answer(answer: &Value) -> Option<bool> {
    if answer["ok"] == true {
        return Some(true);
    }
    let said = answer["description"].as_str().unwrap_or("");
    if said.contains("REACTION_") {
        Some(true)
    } else if said.contains("not found") || said.contains("MESSAGE_ID_INVALID") {
        Some(false)
    } else {
        None
    }
}

/// A 429 pauses that chat's sends for as long as Telegram says (送出限速器,
/// `floodgate::pacer`), whichever path sent it.
fn paused_on_limit(bot: i64, method: &str, body: &Value, error: Option<&ApiError>) {
    if let Some(ApiError::Rejected {
        code: 429,
        retry_after,
    }) = error
    {
        crate::floodgate::pacer::cooled(
            bot,
            body["chat_id"].as_i64().unwrap_or(0),
            method,
            retry_after.unwrap_or(30),
            crate::db::now_millis(),
        );
    }
}
#[derive(Clone)]
pub struct Telegram {
    client: Client,
    base: String,
    token: String,
}
impl Telegram {
    pub fn new(base: &str, token: &str) -> anyhow::Result<Self> {
        Ok(Self {
            client: Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(45))
                .redirect(reqwest::redirect::Policy::none())
                // HTTP/2 multiplexes every call (including the 25s long poll) over one
                // connection, so sends no longer pay a fresh TLS handshake. Ping the
                // connection so a silently dead one fails fast instead of stalling all
                // calls until the request timeout.
                .http2_keep_alive_interval(Duration::from_secs(30))
                .http2_keep_alive_timeout(Duration::from_secs(10))
                .http2_keep_alive_while_idle(true)
                .build()?,
            base: base.trim_end_matches('/').into(),
            token: token.into(),
        })
    }
    async fn response(response: Result<reqwest::Response, reqwest::Error>) -> Result<Value, Said> {
        // reqwest errors contain the token-bearing request URL. Never retain/display them.
        let response = response.map_err(|_| (ApiError::Transport, None))?;
        let code = response.status().as_u16() as i64;
        let body: Value = response
            .json()
            .await
            .map_err(|_| (ApiError::InvalidResponse, None))?;
        if body["ok"] == true {
            return Ok(body["result"].clone());
        }
        // The platform's words name the refusal, never the token.
        let said = body["description"]
            .as_str()
            .map(|s| s.chars().take(SAID_CHARS).collect());
        Err((
            ApiError::Rejected {
                code: body["error_code"].as_i64().unwrap_or(code),
                retry_after: body["parameters"]["retry_after"].as_u64(),
            },
            said,
        ))
    }
    /// The bot's id: the token's part before the colon.
    fn bot(&self) -> i64 {
        self.token
            .split_once(':')
            .and_then(|(id, _)| id.parse().ok())
            .unwrap_or(0)
    }
    pub async fn identity(&self) -> Result<Value, ApiError> {
        self.call("getMe", json!({})).await
    }
    pub async fn download_file(&self, file_id: &str, max_size: usize) -> Result<Vec<u8>, ApiError> {
        let file = self.call("getFile", json!({"file_id":file_id})).await?;
        if file["file_size"]
            .as_u64()
            .is_some_and(|n| n > max_size as u64)
        {
            return Err(ApiError::InvalidResponse);
        }
        let path = file["file_path"]
            .as_str()
            .ok_or(ApiError::InvalidResponse)?;
        if path.contains("..") || path.starts_with('/') || path.contains('?') || path.contains('#')
        {
            return Err(ApiError::InvalidResponse);
        }
        let started = std::time::Instant::now();
        let mut response = self
            .client
            .get(format!("{}/file/bot{}/{}", self.base, self.token, path))
            .send()
            .await
            .map_err(|_| ApiError::Transport)?;
        if !response.status().is_success() {
            return Err(ApiError::Rejected {
                code: response.status().as_u16() as i64,
                retry_after: None,
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ApiError::Transport)? {
            if bytes.len() + chunk.len() > max_size {
                return Err(ApiError::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        // The file path carries the token: only size and time are logged.
        tracing::info!(
            bytes = bytes.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "telegram file download"
        );
        Ok(bytes)
    }
}
#[async_trait]
impl BotApi for Telegram {
    async fn download(&self, file_id: &str, max_size: usize) -> Result<Vec<u8>, ApiError> {
        self.download_file(file_id, max_size).await
    }
    async fn message_exists(&self, chat: i64, message: i64) -> Option<bool> {
        // The answer's wording matters here, which `call` does not keep.
        let started = std::time::Instant::now();
        let body = exists_body(chat, message);
        let answer: Option<Value> = match self
            .client
            .post(format!(
                "{}/bot{}/setMessageReaction",
                self.base, self.token
            ))
            .json(&body)
            .send()
            .await
        {
            Ok(response) => response.json().await.ok(),
            // The error carries the token-bearing URL: never kept.
            Err(_) => None,
        };
        let limited =
            answer
                .as_ref()
                .filter(|a| a["error_code"] == 429)
                .map(|a| ApiError::Rejected {
                    code: 429,
                    retry_after: a["parameters"]["retry_after"].as_u64(),
                });
        paused_on_limit(self.bot(), "setMessageReaction", &body, limited.as_ref());
        let exists = answer.as_ref().and_then(exists_answer);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if crate::lograte::note("telegram call", elapsed_ms, exists.is_some()) {
            tracing::info!(
                method = "setMessageReaction",
                elapsed_ms,
                ok = exists.is_some(),
                "telegram call"
            );
        }
        exists
    }
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.call_said(method, body)
            .await
            .map_err(|(error, _)| error)
    }
    async fn call_said(&self, method: &str, mut body: Value) -> Result<Value, Said> {
        if !method.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err((ApiError::InvalidResponse, None));
        }
        super::style::paint_for(self.bot(), &mut body);
        let started = std::time::Instant::now();
        let result = Self::response(
            self.client
                .post(format!("{}/bot{}/{}", self.base, self.token, method))
                .json(&body)
                .send()
                .await,
        )
        .await;
        paused_on_limit(
            self.bot(),
            method,
            &body,
            result.as_ref().err().map(|(error, _)| error),
        );
        // Timing evidence per platform round trip; the body and URL carry the
        // token and chat data and are never logged. In a burst the lines
        // are counted and summarized instead (`lograte`).
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if crate::lograte::note("telegram call", elapsed_ms, result.is_ok()) {
            tracing::info!(method, elapsed_ms, ok = result.is_ok(), "telegram call");
        }
        result
    }
    async fn upload(
        &self,
        method: &str,
        field: &str,
        bytes: Vec<u8>,
        filename: &str,
        mut body: Value,
    ) -> Result<Value, ApiError> {
        if !method.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(ApiError::InvalidResponse);
        }
        super::style::paint_for(self.bot(), &mut body);
        let size = bytes.len();
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        let mut form = reqwest::multipart::Form::new().part(
            field.to_owned(),
            reqwest::multipart::Part::bytes(bytes).file_name(filename.to_owned()),
        );
        let object = body.as_object().ok_or(ApiError::InvalidResponse)?;
        for (key, value) in object {
            form = form.text(
                key.clone(),
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            );
        }
        let started = std::time::Instant::now();
        let result = Self::response(
            self.client
                .post(format!("{}/bot{}/{}", self.base, self.token, method))
                .multipart(form)
                .send()
                .await,
        )
        .await
        .map_err(|(error, _)| error);
        paused_on_limit(
            self.bot(),
            method,
            &serde_json::json!({ "chat_id": chat }),
            result.as_ref().err(),
        );
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if crate::lograte::note("telegram upload", elapsed_ms, result.is_ok()) {
            tracing::info!(
                method,
                bytes = size,
                elapsed_ms,
                ok = result.is_ok(),
                "telegram upload"
            );
        }
        result
    }
}
