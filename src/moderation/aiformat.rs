//! AI 連線格式 (1.1 補五十六, 10-26, the user: 「不管今天我們是用 Claude
//! 的，還是使用 Open Code 的，還是使用 Open AI 的，我們都可以要自己去制定自己
//! 的格式，來適應這個背後不同的模型」). One question to a model, asked the
//! way its service takes it, and its answer read back:
//!
//! - `openai`: OpenAI-compatible chat completions (OpenCode Zen, OpenAI,
//!   DeepSeek, 通義 compatible mode, OpenRouter…), `Authorization: Bearer`.
//!   The path is added to the address unless it already ends in a version
//!   (`…/compatible-mode/v1` takes `/chat/completions`; `opencode.ai/zen`
//!   takes `/v1/chat/completions`, as before). Only this format offers
//!   OpenCode's `/v1/systemone` screening.
//! - `anthropic`: Claude's Messages API, `x-api-key` and `anthropic-version`
//!   (2026-10-21, which refuses `temperature`: none is sent).
//! - `gemini`: Google's `generateContent`, `x-goog-api-key`.
//! - `custom`: the owners' own template: the address, the headers, the
//!   request body with placeholders, and where the answer is in the reply.
//!   Never streamed.
//!
//! The built-in formats take the owners' extra fields too (`extra`, a JSON
//! object merged into every request: `{"reasoning_effort":"low"}`,
//! `{"output_config":{"effort":"low"}}`…).
use anyhow::{Result, bail, ensure};
use serde_json::{Map, Value, json};

/// The Messages API version the `anthropic` format sends.
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// The least room the `anthropic` and `gemini` formats give an answer: their
/// newer models think within it before they answer.
pub const THINKING_TOKENS: u32 = 1024;
/// A template's or the extra fields' longest text, in bytes.
pub const MAX_TEMPLATE: usize = 4000;
/// Headers a template may set.
const MAX_HEADERS: usize = 10;
/// The placeholders a template may use (`{{name}}`).
pub const PLACEHOLDERS: [&str; 11] = [
    "model",
    "system",
    "prompt",
    "messages",
    "history",
    "max_tokens",
    "temperature",
    "image",
    "image_type",
    "image_url",
    "key",
];

/// How a connection talks to its service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Openai,
    Anthropic,
    Gemini,
    Custom,
}
impl Format {
    pub const ALL: [Format; 4] = [Self::Openai, Self::Anthropic, Self::Gemini, Self::Custom];
    /// As kept; anything else reads as `openai`, what every connection was
    /// before formats.
    pub fn of(name: &str) -> Self {
        Self::parse(name).unwrap_or_default()
    }
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "openai" | "" => Some(Self::Openai),
            "anthropic" | "claude" => Some(Self::Anthropic),
            "gemini" | "google" => Some(Self::Gemini),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Custom => "custom",
        }
    }
    /// The address a new connection of this format starts with.
    pub fn default_base(self) -> &'static str {
        match self {
            Self::Openai => "https://opencode.ai/zen",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com",
            Self::Custom => "",
        }
    }
    /// Whether answers may stream.
    pub fn streams(self) -> bool {
        self != Self::Custom
    }
}

/// A picture shown with a turn: its type and its bytes in base64.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub mime: String,
    pub data: String,
}
impl Picture {
    pub fn data_uri(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.data)
    }
}
/// One turn of a question: `system`, `user` or `assistant`.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub role: &'static str,
    pub text: String,
    pub picture: Option<Picture>,
}
impl Turn {
    pub fn new(role: &'static str, text: impl Into<String>) -> Self {
        Self {
            role,
            text: text.into(),
            picture: None,
        }
    }
}
/// One question to a model.
#[derive(Clone, Debug)]
pub struct Ask {
    pub model: String,
    pub turns: Vec<Turn>,
    pub max_tokens: u32,
    /// `None`: the model's own (and never sent to `anthropic`).
    pub temperature: Option<f64>,
    pub stream: bool,
}

/// The owners' template (`custom`).
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// The address; `{{model}}` and `{{key}}` may be in it.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The request body, placeholders in its strings.
    pub body: Value,
    /// Where the answer's text is in the reply: keys and array indexes.
    pub answer: Vec<String>,
}
/// A request ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}
/// One line of a streamed answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Piece(String),
    Done,
    Other,
}

/// One connection as it is asked: its format, address, opened key and the
/// owners' extra fields or template.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub format: Format,
    pub base: String,
    pub key: String,
    pub extra: Map<String, Value>,
    pub template: Option<Template>,
}
impl Endpoint {
    /// A plain OpenAI-compatible endpoint (what every connection was before
    /// formats).
    pub fn openai(base: &str, key: &str) -> Self {
        Self {
            format: Format::Openai,
            base: base.trim_end_matches('/').to_owned(),
            key: key.trim().to_owned(),
            extra: Map::new(),
            template: None,
        }
    }
    /// The request asking `ask`.
    pub fn request(&self, ask: &Ask) -> Request {
        let mut request = match self.format {
            Format::Openai => Request {
                url: format!("{}/chat/completions", openai_root(&self.base)),
                headers: vec![("Authorization".into(), format!("Bearer {}", self.key))],
                body: openai_body(ask),
            },
            Format::Anthropic => Request {
                url: anthropic_url(&self.base),
                headers: vec![
                    ("x-api-key".into(), self.key.clone()),
                    ("anthropic-version".into(), ANTHROPIC_VERSION.into()),
                ],
                body: anthropic_body(ask),
            },
            Format::Gemini => Request {
                url: gemini_url(&self.base, &ask.model, ask.stream),
                headers: vec![("x-goog-api-key".into(), self.key.clone())],
                body: gemini_body(ask),
            },
            Format::Custom => {
                return match &self.template {
                    Some(template) => custom_request(template, &self.key, ask),
                    // Unusable: `usable` keeps it from being asked.
                    None => Request {
                        url: String::new(),
                        headers: vec![],
                        body: Value::Null,
                    },
                };
            }
        };
        merge(&mut request.body, &self.extra);
        if !ask.stream
            && let Some(body) = request.body.as_object_mut()
        {
            body.remove("stream");
        }
        request
    }
    /// OpenCode's screening (`/v1/systemone`), for the `openai` format.
    pub fn systemone(&self, model: &str, text: &str, instructions: &str) -> Request {
        Request {
            url: format!("{}/systemone", openai_root(&self.base)),
            headers: vec![("Authorization".into(), format!("Bearer {}", self.key))],
            body: json!({
                "model": model,
                "state": format!("Telegram待审文本: {text}"),
                "questions": {"question": {"type": "noul", "instructions": instructions}},
            }),
        }
    }
    /// The answer's text in a reply; only a non-empty text counts.
    pub fn answer(&self, reply: &Value) -> Option<String> {
        let text = match self.format {
            Format::Openai => reply["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_owned),
            Format::Anthropic => Some(anthropic_text(reply)),
            Format::Gemini => Some(gemini_text(reply)),
            Format::Custom => self
                .template
                .as_ref()
                .and_then(|template| at_path(reply, &template.answer))
                .and_then(|found| match found {
                    Value::String(text) => Some(text.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                }),
        }?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
    /// `answer`, or (openai) a reasoning model's `reasoning_content` when it
    /// gave no answer: the review's JSON may sit there (09-28).
    pub fn answer_or_reasoning(&self, reply: &Value) -> Option<String> {
        self.answer(reply).or_else(|| {
            (self.format == Format::Openai)
                .then(|| reply["choices"][0]["message"]["reasoning_content"].as_str())
                .flatten()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        })
    }
    /// One server-sent line of a streamed answer.
    pub fn event(&self, line: &[u8]) -> Event {
        let Some(data) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.trim().strip_prefix("data:"))
        else {
            return Event::Other;
        };
        let data = data.trim();
        if data == "[DONE]" {
            return Event::Done;
        }
        let Ok(piece) = serde_json::from_str::<Value>(data) else {
            return Event::Other;
        };
        let text = match self.format {
            Format::Openai => piece["choices"][0]["delta"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            Format::Anthropic => match piece["type"].as_str() {
                Some("message_stop") => return Event::Done,
                Some("content_block_delta") if piece["delta"]["type"] == "text_delta" => {
                    piece["delta"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                }
                _ => String::new(),
            },
            Format::Gemini => gemini_text(&piece),
            Format::Custom => String::new(),
        };
        if text.is_empty() {
            Event::Other
        } else {
            Event::Piece(text)
        }
    }
}

/// Whether a path ends in an API version (`v1`, `v1beta`, `v4`).
fn versioned(base: &str) -> bool {
    let path = url::Url::parse(base)
        .map(|url| url.path().trim_end_matches('/').to_owned())
        .unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or("");
    last.len() >= 2
        && last.starts_with('v')
        && last[1..].starts_with(|c: char| c.is_ascii_digit())
        && last[1..].chars().all(|c| c.is_ascii_alphanumeric())
}
fn strip_any<'a>(base: &'a str, endings: &[&str]) -> &'a str {
    let base = base.trim_end_matches('/');
    endings
        .iter()
        .find_map(|ending| base.strip_suffix(ending))
        .unwrap_or(base)
        .trim_end_matches('/')
}
/// The OpenAI-compatible root the paths go under: an address that already
/// ends in a version (`…/v1`, `…/v1beta/openai`) as it is, any other with
/// `/v1` (`https://opencode.ai/zen`, as before). A pasted endpoint
/// (`…/chat/completions`, `…/models`) is read as its root.
pub fn openai_root(base: &str) -> String {
    let base = strip_any(base, &["/chat/completions", "/systemone", "/models"]);
    if versioned(base) || base.ends_with("/openai") {
        base.to_owned()
    } else {
        format!("{base}/v1")
    }
}
pub fn anthropic_url(base: &str) -> String {
    let base = strip_any(base, &["/messages"]);
    if versioned(base) {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}
pub fn gemini_url(base: &str, model: &str, stream: bool) -> String {
    let base = strip_any(base, &["/models"]);
    let root = if versioned(base) {
        base.to_owned()
    } else {
        format!("{base}/v1beta")
    };
    let model = model.trim().trim_start_matches("models/");
    if stream {
        format!("{root}/models/{model}:streamGenerateContent?alt=sse")
    } else {
        format!("{root}/models/{model}:generateContent")
    }
}

fn openai_messages(ask: &Ask, with_system: bool) -> Vec<Value> {
    ask.turns
        .iter()
        .filter(|turn| with_system || turn.role != "system")
        .map(|turn| match &turn.picture {
            None => json!({"role": turn.role, "content": turn.text}),
            Some(picture) => json!({"role": turn.role, "content": [
                {"type": "text", "text": turn.text},
                {"type": "image_url", "image_url": {"url": picture.data_uri()}},
            ]}),
        })
        .collect()
}
/// A number as JSON: a whole one as an integer (`0`, not `0.0`).
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}
fn openai_body(ask: &Ask) -> Value {
    let mut body = json!({
        "model": ask.model,
        "messages": openai_messages(ask, true),
    });
    if let Some(temperature) = ask.temperature {
        body["temperature"] = number(temperature);
    }
    body["max_tokens"] = json!(ask.max_tokens);
    if ask.stream {
        body["stream"] = json!(true);
    }
    body
}
/// The system turns, together.
fn system_of(ask: &Ask) -> String {
    ask.turns
        .iter()
        .filter(|turn| turn.role == "system")
        .map(|turn| turn.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}
fn anthropic_body(ask: &Ask) -> Value {
    let messages: Vec<Value> = ask
        .turns
        .iter()
        .filter(|turn| turn.role != "system")
        .map(|turn| match &turn.picture {
            None => json!({"role": turn.role, "content": turn.text}),
            Some(picture) => json!({"role": turn.role, "content": [
                {"type": "image", "source": {"type": "base64", "media_type": picture.mime, "data": picture.data}},
                {"type": "text", "text": turn.text},
            ]}),
        })
        .collect();
    let mut body = json!({
        "model": ask.model,
        "max_tokens": ask.max_tokens.max(THINKING_TOKENS),
        "messages": messages,
    });
    let system = system_of(ask);
    if !system.is_empty() {
        body["system"] = json!(system);
    }
    if ask.stream {
        body["stream"] = json!(true);
    }
    body
}
fn anthropic_text(reply: &Value) -> String {
    reply["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect()
}
fn gemini_body(ask: &Ask) -> Value {
    let contents: Vec<Value> = ask
        .turns
        .iter()
        .filter(|turn| turn.role != "system")
        .map(|turn| {
            let mut parts = vec![json!({"text": turn.text})];
            if let Some(picture) = &turn.picture {
                parts.push(
                    json!({"inline_data": {"mime_type": picture.mime, "data": picture.data}}),
                );
            }
            json!({"role": if turn.role == "assistant" { "model" } else { "user" }, "parts": parts})
        })
        .collect();
    let mut config = json!({"maxOutputTokens": ask.max_tokens.max(THINKING_TOKENS)});
    if let Some(temperature) = ask.temperature {
        config["temperature"] = number(temperature);
    }
    let mut body = json!({"contents": contents, "generationConfig": config});
    let system = system_of(ask);
    if !system.is_empty() {
        body["systemInstruction"] = json!({"parts": [{"text": system}]});
    }
    body
}
/// The answer's parts, thoughts aside.
fn gemini_text(reply: &Value) -> String {
    reply["candidates"][0]["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["thought"] != true)
        .filter_map(|part| part["text"].as_str())
        .collect()
}

/// Merge the owners' extra fields into a body: objects key by key, anything
/// else replaced.
pub fn merge(body: &mut Value, extra: &Map<String, Value>) {
    let Some(target) = body.as_object_mut() else {
        return;
    };
    for (key, value) in extra {
        match (target.get_mut(key), value) {
            (Some(existing @ Value::Object(_)), Value::Object(more)) => merge(existing, more),
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
    }
}

/// What the placeholders stand for in one question.
fn values(ask: &Ask, key: &str) -> Map<String, Value> {
    let picture = ask.turns.iter().find_map(|turn| turn.picture.as_ref());
    let prompt = ask
        .turns
        .iter()
        .rev()
        .find(|turn| turn.role == "user")
        .map(|turn| turn.text.clone())
        .unwrap_or_default();
    let mut values = Map::new();
    values.insert("model".into(), json!(ask.model));
    values.insert("system".into(), json!(system_of(ask)));
    values.insert("prompt".into(), json!(prompt));
    values.insert("messages".into(), json!(openai_messages(ask, true)));
    values.insert("history".into(), json!(openai_messages(ask, false)));
    values.insert("max_tokens".into(), json!(ask.max_tokens));
    values.insert("temperature".into(), number(ask.temperature.unwrap_or(0.7)));
    values.insert(
        "image".into(),
        json!(picture.map(|p| p.data.clone()).unwrap_or_default()),
    );
    values.insert(
        "image_type".into(),
        json!(picture.map(|p| p.mime.clone()).unwrap_or_default()),
    );
    values.insert(
        "image_url".into(),
        json!(picture.map(Picture::data_uri).unwrap_or_default()),
    );
    values.insert("key".into(), json!(key));
    values
}
/// A value's text in a longer string.
fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
/// `{{name}}`s in `text` replaced; the names that are not placeholders left.
fn fill(text: &str, values: &Map<String, Value>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) if values.contains_key(after[..end].trim()) => {
                out.push_str(&as_text(&values[after[..end].trim()]));
                rest = &after[end + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
/// The template's body with its placeholders replaced: a string that is
/// one placeholder alone takes its value as it is (`"{{messages}}"` an
/// array, `"{{max_tokens}}"` a number); placeholders inside other words are
/// written in as text. Done on the parsed JSON, so no value can break out
/// of its string.
fn render(template: &Value, values: &Map<String, Value>) -> Value {
    match template {
        Value::String(text) => {
            let trimmed = text.trim();
            if let Some(name) = trimmed
                .strip_prefix("{{")
                .and_then(|t| t.strip_suffix("}}"))
                .map(str::trim)
                && !name.contains("{{")
                && let Some(value) = values.get(name)
            {
                return value.clone();
            }
            Value::String(fill(text, values))
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| render(v, values)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), render(v, values)))
                .collect(),
        ),
        other => other.clone(),
    }
}
fn custom_request(template: &Template, key: &str, ask: &Ask) -> Request {
    let values = values(ask, key);
    Request {
        url: fill(&template.url, &values),
        headers: template
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), fill(value, &values)))
            .collect(),
        // The key goes in the address or a header, never the body.
        body: render(&template.body, &{
            let mut values = values.clone();
            values.insert("key".into(), json!(""));
            values
        }),
    }
}
/// The value at `path` (keys, and indexes into arrays).
pub fn at_path<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |at, step| match at {
        Value::Array(items) => items.get(step.parse::<usize>().ok()?),
        Value::Object(fields) => fields.get(step),
        _ => None,
    })
}

/// The placeholder names used in `text`.
fn named(text: &str) -> Vec<String> {
    let mut names = vec![];
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        names.push(after[..end].trim().to_owned());
        rest = &after[end + 2..];
    }
    names
}
/// Whether words look like a key typed where `{{key}}` belongs: a run of 24
/// or more letters and digits, both.
pub fn looks_like_secret(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| {
        run.len() >= 24
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic())
    })
}
fn check_names(text: &str, allow_key: bool) -> Result<()> {
    for name in named(text) {
        ensure!(
            PLACEHOLDERS.contains(&name.as_str()),
            "模板裡有不認得的佔位符；可用的有 {{{{model}}}}、{{{{system}}}}、{{{{prompt}}}}、{{{{messages}}}}、{{{{history}}}}、{{{{max_tokens}}}}、{{{{temperature}}}}、{{{{image}}}}、{{{{image_type}}}}、{{{{image_url}}}}、{{{{key}}}}。"
        );
        ensure!(
            allow_key || name != "key",
            "{{{{key}}}} 只能放在網址或標頭，不能放在請求內容。"
        );
    }
    Ok(())
}
/// A template's address: http(s), a host, no credentials or fragment; a
/// query is allowed (`?api-version=…`). Placeholders count as letters.
pub fn check_url(url: &str) -> Result<()> {
    let url = url.trim();
    ensure!(
        !url.is_empty() && url.len() <= 1024,
        "請填入模板的請求網址。"
    );
    check_names(url, true)?;
    ensure!(
        !looks_like_secret(&url.replace("{{key}}", "")),
        "網址裡像是直接寫了金鑰：請把金鑰填在金鑰欄，網址裡寫 {{{{key}}}}。"
    );
    let probe = url.replace("{{model}}", "model").replace("{{key}}", "key");
    ensure!(
        url::Url::parse(&probe).is_ok_and(|parsed| {
            matches!(parsed.scheme(), "https" | "http")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none()
        }),
        "模板的請求網址要是 https:// 開頭、不含帳號密碼的網址。"
    );
    Ok(())
}
/// Header lines `Name: value`, at most ten.
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>> {
    let mut headers = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            bail!("標頭每行要寫成「名稱: 內容」。");
        };
        let (name, value) = (name.trim(), value.trim());
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                && !value.is_empty()
                && value.len() <= 512
                && !value.contains(['\r', '\n']),
            "標頭每行要寫成「名稱: 內容」。"
        );
        check_names(value, true)?;
        ensure!(
            !looks_like_secret(&value.replace("{{key}}", "")),
            "標頭裡像是直接寫了金鑰：請把金鑰填在金鑰欄，標頭裡寫 {{{{key}}}}。"
        );
        headers.push((name.to_owned(), value.to_owned()));
    }
    ensure!(headers.len() <= MAX_HEADERS, "標頭最多 10 行。");
    Ok(headers)
}
/// A template's request body: a JSON object within `MAX_TEMPLATE`.
pub fn parse_body(text: &str) -> Result<Value> {
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_TEMPLATE,
        "請求內容模板要是 JSON，最多 4000 字。"
    );
    let body: Value =
        serde_json::from_str(text).map_err(|_| anyhow::anyhow!("請求內容模板不是正確的 JSON。"))?;
    ensure!(
        body.is_object(),
        "請求內容模板要是一個 JSON 物件（{{…}}）。"
    );
    check_names(text, false)?;
    Ok(body)
}
/// Where the answer is: keys and indexes joined by dots
/// (`choices.0.message.content`).
pub fn parse_answer(text: &str) -> Result<Vec<String>> {
    let text = text.trim();
    let path: Vec<String> = text.split('.').map(|s| s.trim().to_owned()).collect();
    ensure!(
        !text.is_empty()
            && text.len() <= 160
            && path.len() <= 16
            && path.iter().all(|step| {
                !step.is_empty()
                    && step
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            }),
        "回答位置要寫成用點隔開的欄位，例如 choices.0.message.content。"
    );
    Ok(path)
}
/// The extra fields of a built-in format: a JSON object (blank: none).
pub fn parse_extra(text: &str) -> Result<Map<String, Value>> {
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    ensure!(text.len() <= MAX_TEMPLATE, "額外參數最多 4000 字。");
    let Ok(Value::Object(mut extra)) = serde_json::from_str::<Value>(text) else {
        bail!("額外參數要是一個 JSON 物件，例如 {{\"reasoning_effort\":\"low\"}}。");
    };
    ensure!(
        !looks_like_secret(text),
        "額外參數裡像是寫了金鑰：金鑰請填在金鑰欄。"
    );
    // Whether to stream is the bot's to say.
    extra.remove("stream");
    Ok(extra)
}
/// A whole template from its four parts as kept.
pub fn template(url: &str, headers: &str, body: &str, answer: &str) -> Result<Template> {
    check_url(url)?;
    Ok(Template {
        url: url.trim().to_owned(),
        headers: parse_headers(headers)?,
        body: parse_body(body)?,
        answer: parse_answer(answer)?,
    })
}
/// Whether a template sends the key anywhere.
pub fn uses_key(url: &str, headers: &str) -> bool {
    url.contains("{{key}}") || headers.contains("{{key}}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(stream: bool) -> Ask {
        Ask {
            model: "m".into(),
            turns: vec![Turn::new("system", "规则"), Turn::new("user", "你好")],
            max_tokens: 100,
            temperature: Some(0.1),
            stream,
        }
    }

    #[test]
    fn openai_paths_follow_the_address() {
        for (base, url) in [
            (
                "https://opencode.ai/zen",
                "https://opencode.ai/zen/v1/chat/completions",
            ),
            (
                "https://opencode.ai/zen/",
                "https://opencode.ai/zen/v1/chat/completions",
            ),
            (
                "https://ali-wsa.apipro.ai/compatible-mode/v1",
                "https://ali-wsa.apipro.ai/compatible-mode/v1/chat/completions",
            ),
            (
                "https://ali-wsa.apipro.ai/compatible-mode/v1/models",
                "https://ali-wsa.apipro.ai/compatible-mode/v1/chat/completions",
            ),
            (
                "https://api.openai.com",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                "https://openrouter.ai/api/v1",
                "https://openrouter.ai/api/v1/chat/completions",
            ),
            (
                "https://generativelanguage.googleapis.com/v1beta/openai",
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            ),
            (
                "https://ai.lfree.org/bot/Oqa3RDYItX61",
                "https://ai.lfree.org/bot/Oqa3RDYItX61/v1/chat/completions",
            ),
            (
                "https://x.example/v1/chat/completions",
                "https://x.example/v1/chat/completions",
            ),
        ] {
            let endpoint = Endpoint::openai(base, "k");
            assert_eq!(endpoint.request(&ask(false)).url, url, "{base}");
        }
        assert_eq!(
            Endpoint::openai("https://opencode.ai/zen", "k")
                .systemone("jev", "t", "q")
                .url,
            "https://opencode.ai/zen/v1/systemone"
        );
    }

    #[test]
    fn claude_takes_its_own_shape() {
        let endpoint = Endpoint {
            format: Format::Anthropic,
            base: "https://api.anthropic.com".into(),
            key: "sk-ant".into(),
            extra: Map::new(),
            template: None,
        };
        let mut question = ask(false);
        question.turns[1].picture = Some(Picture {
            mime: "image/png".into(),
            data: "AAAA".into(),
        });
        let request = endpoint.request(&question);
        assert_eq!(request.url, "https://api.anthropic.com/v1/messages");
        assert!(
            request
                .headers
                .contains(&("x-api-key".into(), "sk-ant".into()))
        );
        assert!(
            request
                .headers
                .contains(&("anthropic-version".into(), ANTHROPIC_VERSION.into()))
        );
        assert_eq!(request.body["system"], "规则");
        assert!(request.body.get("temperature").is_none());
        assert_eq!(request.body["max_tokens"], THINKING_TOKENS);
        let content = &request.body["messages"][0]["content"];
        assert_eq!(content[0]["source"]["data"], "AAAA");
        assert_eq!(content[1]["text"], "你好");
        let reply =
            json!({"content":[{"type":"thinking","thinking":""},{"type":"text","text":" 好的 "}]});
        assert_eq!(endpoint.answer(&reply).as_deref(), Some("好的"));
        assert_eq!(
            endpoint.event(
                r#"data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"嗨"}}"#
                    .as_bytes()
            ),
            Event::Piece("嗨".into())
        );
        assert_eq!(
            endpoint.event(br#"data: {"type":"message_stop"}"#),
            Event::Done
        );
        assert_eq!(
            anthropic_url("https://proxy.example/anthropic/v1"),
            "https://proxy.example/anthropic/v1/messages"
        );
    }

    #[test]
    fn gemini_takes_its_own_shape() {
        let endpoint = Endpoint {
            format: Format::Gemini,
            base: "https://generativelanguage.googleapis.com".into(),
            key: "g".into(),
            extra: Map::new(),
            template: None,
        };
        let request = endpoint.request(&Ask {
            model: "gemini-2.5-flash".into(),
            ..ask(true)
        });
        assert_eq!(
            request.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            request.body["systemInstruction"]["parts"][0]["text"],
            "规则"
        );
        assert_eq!(request.body["contents"][0]["role"], "user");
        assert_eq!(request.body["generationConfig"]["temperature"], 0.1);
        let reply = json!({"candidates":[{"content":{"parts":[{"text":"想","thought":true},{"text":"答"}]}}]});
        assert_eq!(endpoint.answer(&reply).as_deref(), Some("答"));
    }

    #[test]
    fn the_owners_extra_fields_are_merged() {
        let mut endpoint = Endpoint::openai("https://x.example/v1", "k");
        endpoint.extra = parse_extra(r#"{"reasoning_effort":"low","stream":true}"#).unwrap();
        let request = endpoint.request(&ask(false));
        assert_eq!(request.body["reasoning_effort"], "low");
        assert!(request.body.get("stream").is_none());
        assert!(parse_extra("[1]").is_err());
        assert!(parse_extra(r#"{"api_key":"dummy0000000000000000000000x"}"#).is_err());
    }

    #[test]
    fn a_template_fills_its_placeholders() {
        let template = template(
            "https://llm.example/api/chat?model={{model}}",
            "Authorization: Bearer {{key}}\nX-Team: 示範群管",
            r#"{"model":"{{model}}","messages":"{{history}}","system":"规则：{{system}}","options":{"num_predict":"{{max_tokens}}"}}"#,
            "message.content",
        )
        .unwrap();
        let endpoint = Endpoint {
            format: Format::Custom,
            base: String::new(),
            key: "secret".into(),
            extra: Map::new(),
            template: Some(template),
        };
        let request = endpoint.request(&ask(false));
        assert_eq!(request.url, "https://llm.example/api/chat?model=m");
        assert_eq!(request.headers[0].1, "Bearer secret");
        assert_eq!(request.body["messages"][0]["content"], "你好");
        assert_eq!(request.body["system"], "规则：规则");
        assert_eq!(request.body["options"]["num_predict"], 100);
        assert_eq!(
            endpoint
                .answer(&json!({"message":{"content":"答"}}))
                .as_deref(),
            Some("答")
        );
        assert!(parse_body(r#"{"k":"{{key}}"}"#).is_err());
        assert!(parse_body(r#"{"k":"{{nope}}"}"#).is_err());
        assert!(parse_body("not json").is_err());
        assert!(parse_headers("Authorization: Bearer dummy0000000000000000000000x").is_err());
        assert!(check_url("ftp://x.example").is_err());
        assert!(parse_answer("choices..content").is_err());
    }
}
