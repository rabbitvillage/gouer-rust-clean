use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Scope {
    pub tenant: String,
    pub chat: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub is_premium: bool,
    #[serde(default)]
    pub language_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub username: String,
}
impl Chat {
    pub fn is_group(&self) -> bool {
        matches!(self.kind.as_str(), "group" | "supergroup")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub message_id: i64,
    pub chat: Chat,
    pub date: i64,
    #[serde(default)]
    pub from: Option<User>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub edit_date: Option<i64>,
    #[serde(default)]
    pub entities: Vec<Value>,
    #[serde(default)]
    pub caption_entities: Vec<Value>,
    #[serde(default)]
    pub new_chat_members: Vec<User>,
    #[serde(default)]
    pub reply_to_message: Option<Box<Message>>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
impl Message {
    pub fn text(&self) -> String {
        self.text
            .clone()
            .or_else(|| self.caption.clone())
            .unwrap_or_else(|| rich_text(self.extra.get("rich_message").unwrap_or(&Value::Null)))
    }
    /// What marks `text()`: the platform's entities, or, for a rich message
    /// (which carries none), those its formatting stands for (`rich_shown`).
    pub fn marks(&self) -> Vec<Cow<'_, Value>> {
        if self.text.is_none()
            && self.caption.is_none()
            && let Some(rich) = self.extra.get("rich_message")
        {
            return rich_shown(rich).1.into_iter().map(Cow::Owned).collect();
        }
        self.entities
            .iter()
            .chain(self.caption_entities.iter())
            .map(Cow::Borrowed)
            .collect()
    }
    pub fn media(&self) -> Option<(&'static str, String)> {
        if let Some(photo) = self
            .extra
            .get("photo")
            .and_then(Value::as_array)
            .and_then(|v| v.last())
            .and_then(|v| v.get("file_id"))
            .and_then(Value::as_str)
        {
            return Some(("photo", photo.into()));
        }
        for kind in [
            "video",
            "animation",
            "audio",
            "document",
            "voice",
            "video_note",
            "sticker",
        ] {
            if let Some(id) = self
                .extra
                .get(kind)
                .and_then(|v| v.get("file_id"))
                .and_then(Value::as_str)
            {
                return Some((kind, id.into()));
            }
        }
        None
    }
    /// What a file holds by its type, when the message is a file: a photo
    /// or a video sent as a file (09-29 R53, R54) counts as one. `None` for
    /// any other file or message (a GIF also carries its file, but is an
    /// animation).
    pub fn file_media(&self) -> Option<&'static str> {
        if self.media()?.0 != "document" {
            return None;
        }
        let mime = self
            .extra
            .get("document")?
            .get("mime_type")?
            .as_str()?
            .to_ascii_lowercase();
        if mime.starts_with("image/") {
            Some("photo")
        } else if mime.starts_with("video/") {
            Some("video")
        } else {
            None
        }
    }
    pub fn is_service(&self) -> bool {
        !self.new_chat_members.is_empty()
            || [
                "left_chat_member",
                "pinned_message",
                "new_chat_title",
                "new_chat_photo",
                "delete_chat_photo",
                "boost_added",
            ]
            .iter()
            .any(|k| self.extra.contains_key(*k))
    }
}

/// The text a rich message shows (`rich_shown`).
pub fn rich_text(value: &Value) -> String {
    rich_shown(value).0
}
/// What a rich message shows (Bot API 10.1, `rich_message`; 10-08: the
/// advertisers' guest bots send nothing else, all in headings): its text,
/// each block, list item, table cell and button on a line of its own, and
/// what marks that text as a plain message's entities would (`url`,
/// `text_link`, `mention`, `text_mention`, `custom_emoji`, offsets in UTF-16
/// units). A link hidden behind other words or a button is a `text_link`.
pub fn rich_shown(value: &Value) -> (String, Vec<Value>) {
    let mut rich = Rich::default();
    rich.walk(value, false);
    (rich.text, rich.marks)
}
/// Where a rich message's objects hold what is shown: a string there, or
/// one reached through arrays alone, is text; any other string says how
/// (a type, an alignment, an anchor's name).
const RICH_SHOWN: [&str; 6] = [
    "summary",
    "text",
    "alternative_text",
    "expression",
    "caption",
    "credit",
];
#[derive(Default)]
struct Rich {
    text: String,
    /// `text`'s length in UTF-16 units, as entities count.
    units: usize,
    marks: Vec<Value>,
}
impl Rich {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.units += text.encode_utf16().count();
    }
    /// What comes next begins a line.
    fn line(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push("\n");
        }
    }
    fn walk(&mut self, value: &Value, shown: bool) {
        match value {
            Value::String(text) if shown => self.push(text),
            Value::Array(items) => {
                for item in items {
                    // Blocks, list items, table rows and cells, buttons.
                    if !shown {
                        self.line();
                    }
                    self.walk(item, shown);
                }
            }
            Value::Object(object) => self.object(object),
            _ => {}
        }
    }
    fn object(&mut self, object: &serde_json::Map<String, Value>) {
        let (from, start) = (self.units, self.text.len());
        // What heads it and its own text, then what it holds (blocks, list
        // items, table cells, a button; fields the schema does not name yet
        // are looked into the same way), then what is written under it.
        for key in ["summary", "text", "alternative_text", "expression"] {
            if let Some(value) = object.get(key) {
                self.walk(value, true);
            }
        }
        for (key, value) in object {
            if RICH_SHOWN.contains(&key.as_str()) {
                continue;
            }
            // Words of its own (a button's, what a button copies) are
            // apart from the text it sits in.
            if value
                .as_object()
                .is_some_and(|held| RICH_SHOWN.iter().any(|key| held.contains_key(*key)))
            {
                self.line();
            }
            self.walk(value, false);
        }
        for key in ["caption", "credit"] {
            if let Some(value) = object.get(key) {
                self.line();
                self.walk(value, true);
            }
        }
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let mut mark = match kind {
            "mention" | "text_mention" | "custom_emoji" => json!({"type":kind}),
            _ => Value::Null,
        };
        // An inline link, or a button that opens one (its own address, a
        // login's or a web app's): in sight only when its words are the
        // address.
        if let Some(url) = object.get("url").and_then(Value::as_str) {
            let bare = |s: &str| {
                let lower = s.trim().to_lowercase();
                lower
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_end_matches('/')
                    .to_owned()
            };
            let words = bare(&self.text[start..]);
            let visible = kind == "url" && !words.is_empty() && words == bare(url);
            mark = json!({"type":if visible { "url" } else { "text_link" },"url":url});
        }
        if !mark.is_null() {
            for key in ["user", "custom_emoji_id"] {
                if let Some(value) = object.get(key) {
                    mark[key] = value.clone();
                }
            }
            mark["offset"] = json!(from);
            mark["length"] = json!(self.units - from);
            self.marks.push(mark);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Callback {
    pub id: String,
    pub from: User,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub edited_message: Option<Message>,
    #[serde(default)]
    pub channel_post: Option<Message>,
    #[serde(default)]
    pub edited_channel_post: Option<Message>,
    #[serde(default)]
    pub callback_query: Option<Callback>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
impl Update {
    pub fn message(&self) -> Option<&Message> {
        self.message
            .as_ref()
            .or(self.edited_message.as_ref())
            .or(self.channel_post.as_ref())
            .or(self.edited_channel_post.as_ref())
    }
    pub fn edited(&self) -> bool {
        self.edited_message.is_some() || self.edited_channel_post.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Effect {
    pub method: String,
    pub body: Value,
}
impl Effect {
    pub fn new(method: &str, body: Value) -> Self {
        Self {
            method: method.into(),
            body,
        }
    }
    pub fn message(chat: i64, text: impl Into<String>) -> Self {
        Self::new(
            "sendMessage",
            serde_json::json!({"chat_id":chat,"text":text.into()}),
        )
    }
    pub fn delete(chat: i64, id: i64) -> Self {
        Self::new(
            "deleteMessage",
            serde_json::json!({"chat_id":chat,"message_id":id}),
        )
    }
}
