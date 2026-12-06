use crate::{
    bot::lang::escape_html,
    model::{Effect, Message, User},
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    pub text: String,
    pub media_kind: Option<String>,
    pub file_id: Option<String>,
    pub buttons: Vec<Vec<Value>>,
    pub entities: Vec<Value>,
    pub html: bool,
    pub animation_mime: String,
}
impl Content {
    pub fn from_message(m: &Message) -> Self {
        let media = m.media();
        Self {
            text: m.text(),
            media_kind: media.as_ref().map(|(k, _)| k.to_string()),
            file_id: media.map(|(_, v)| v),
            buttons: vec![],
            entities: if m.text.is_some() {
                m.entities.clone()
            } else {
                m.caption_entities.clone()
            },
            html: false,
            animation_mime: m
                .extra
                .get("animation")
                .and_then(|v| v["mime_type"].as_str())
                .unwrap_or("")
                .into(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        let limit = if self.file_id.is_some() { 1024 } else { 4096 };
        if self.text.encode_utf16().count() > limit {
            bail!("訊息長度超出平台限制。");
        }
        if self.text.is_empty() && self.file_id.is_none() {
            bail!("請填入訊息或媒體。");
        }
        if self.media_kind.is_some() != self.file_id.is_some() {
            bail!("媒體種類及識別碼必須一起填寫。");
        }
        if let Some(kind) = &self.media_kind
            && !matches!(
                kind.as_str(),
                "photo"
                    | "video"
                    | "animation"
                    | "audio"
                    | "document"
                    | "voice"
                    | "video_note"
                    | "sticker"
            )
        {
            bail!("不支援的媒體種類。");
        }
        validate_buttons(&self.buttons)?;
        Ok(())
    }
    pub fn render(&self, chat: i64, user: Option<&User>, title: &str) -> Result<Effect> {
        self.validate()?;
        let (text, entities) = self.render_text(user, title)?;
        let mut body = json!({"chat_id":chat});
        let method = if let Some(kind) = &self.media_kind {
            body[kind] = json!(self.file_id);
            if !matches!(kind.as_str(), "sticker" | "video_note") {
                body["caption"] = json!(text);
            }
            match kind.as_str() {
                "photo" => "sendPhoto",
                "video" => "sendVideo",
                "animation" => "sendAnimation",
                "audio" => "sendAudio",
                "voice" => "sendVoice",
                "sticker" => "sendSticker",
                "video_note" => "sendVideoNote",
                _ => "sendDocument",
            }
        } else {
            body["text"] = json!(text);
            "sendMessage"
        };
        if self.html {
            body["parse_mode"] = json!("HTML");
        } else if !entities.is_empty() {
            body[if self.file_id.is_some() {
                "caption_entities"
            } else {
                "entities"
            }] = json!(entities);
        }
        if !self.buttons.is_empty() {
            body["reply_markup"] = json!({"inline_keyboard":self.buttons});
        }
        Ok(Effect::new(method, body))
    }
    fn render_text(&self, user: Option<&User>, title: &str) -> Result<(String, Vec<Value>)> {
        let full_name = user.map(|u| {
            format!("{} {}", u.first_name, u.last_name)
                .trim()
                .to_owned()
        });
        // 「@ 新成員」 (10-03, the owner: 歡迎詞要 @ 進來的人的帳號): the
        // account as `@username`, or the name of a member without one; a
        // link to the member either way, so it notifies wherever it stands.
        let at = user.map(|u| {
            if !u.username.is_empty() {
                format!("@{}", u.username)
            } else {
                match full_name.as_deref() {
                    Some(name) if !name.is_empty() => name.to_owned(),
                    _ => u.id.to_string(),
                }
            }
        });
        let values = [
            ("{AT}", at),
            ("{NAME}", full_name.clone()),
            ("{MENTION}", full_name),
            (
                "{GROUPNAME}",
                Some(title.to_owned()).filter(|s| !s.is_empty()),
            ),
            ("{USER}", user.map(|u| u.first_name.clone())),
            ("{ID}", user.map(|u| u.id.to_string())),
            ("{USERNAME}", user.map(|u| u.username.clone())),
            ("{GROUP}", Some(title.to_owned()).filter(|s| !s.is_empty())),
        ];
        // Map original UTF-16 boundaries to output boundaries in one pass so
        // inserted names cannot be interpreted as another template placeholder.
        let mut output = String::new();
        let mut mentions = vec![];
        let mut start_map = vec![0usize; self.text.encode_utf16().count() + 1];
        let mut end_map = start_map.clone();
        let (mut byte, mut old, mut new) = (0, 0, 0);
        while byte < self.text.len() {
            let rest = &self.text[byte..];
            let replacement = values
                .iter()
                .find(|(key, value)| value.is_some() && rest.starts_with(key));
            let (source_len, source_units, replacement) = if let Some((key, Some(value))) =
                replacement
            {
                let linked = matches!(*key, "{MENTION}" | "{AT}");
                if linked
                    && !self.html
                    && let Some(user) = user
                {
                    mentions.push(json!({"type":"text_mention","offset":new,"length":value.encode_utf16().count(),"user":user}));
                }
                (
                    key.len(),
                    key.len(),
                    if self.html && linked {
                        format!(
                            "<a href=\"tg://user?id={}\">{}</a>",
                            user.expect("mention requires user").id,
                            escape_html(value)
                        )
                    } else if self.html {
                        escape_html(value)
                    } else {
                        value.clone()
                    },
                )
            } else {
                let c = rest.chars().next().expect("nonempty remainder");
                (c.len_utf8(), c.len_utf16(), c.to_string())
            };
            let units = replacement.encode_utf16().count();
            start_map[old] = new;
            end_map[old] = new;
            for i in 1..source_units {
                start_map[old + i] = new;
                end_map[old + i] = new + units;
            }
            byte += source_len;
            old += source_units;
            new += units;
            start_map[old] = new;
            end_map[old] = new;
            output.push_str(&replacement);
        }
        if output.encode_utf16().count() > if self.file_id.is_some() { 1024 } else { 4096 } {
            bail!("替換名稱後訊息超出平台長度限制。");
        }
        let mut entities = self.entities.clone();
        for entity in &mut entities {
            let offset = entity["offset"]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("文字格式範圍無效。"))?
                as usize;
            let length = entity["length"]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("文字格式範圍無效。"))?
                as usize;
            let end = offset
                .checked_add(length)
                .filter(|v| *v < end_map.len())
                .ok_or_else(|| anyhow::anyhow!("文字格式範圍無效。"))?;
            entity["offset"] = json!(start_map[offset]);
            entity["length"] = json!(end_map[end] - start_map[offset]);
        }
        entities.extend(mentions);
        Ok((output, entities))
    }
    pub fn inline_result(&self, id: &str, title: &str, user: Option<&User>) -> Result<Value> {
        if self.media_kind.as_deref() == Some("video_note") {
            // Telegram has no cached inline video-note type. Preserve the original
            // bot's text fallback and make that limitation visible in the chooser.
            let mut text = self.clone();
            text.media_kind = None;
            text.file_id = None;
            if text.text.is_empty() {
                text.text = title.into();
            }
            let mut result = text.inline_result(id, title, user)?;
            result["description"] = json!("圓形影片僅發布文字 / Video note: text only");
            return Ok(result);
        }
        let rendered = self.render(0, user, "")?;
        let mut result = json!({"id":id,"title":title});
        if let Some(kind) = &self.media_kind {
            let (kind, field) = match kind.as_str() {
                "photo" => ("photo", "photo_file_id"),
                "video" => ("video", "video_file_id"),
                "audio" => ("audio", "audio_file_id"),
                "document" => ("document", "document_file_id"),
                "voice" => ("voice", "voice_file_id"),
                "sticker" => ("sticker", "sticker_file_id"),
                "animation" if self.animation_mime == "video/mp4" => ("mpeg4_gif", "mpeg4_file_id"),
                "animation" => ("gif", "gif_file_id"),
                _ => bail!("平台不支援以行內素材傳送圓形影片，請改用一般影片。"),
            };
            result["type"] = json!(kind);
            result[field] = json!(self.file_id);
            for key in ["caption", "caption_entities", "parse_mode"] {
                if let Some(value) = rendered.body.get(key) {
                    result[key] = value.clone();
                }
            }
        } else {
            result["type"] = json!("article");
            result["input_message_content"] = json!({"message_text":rendered.body["text"]});
            for key in ["entities", "parse_mode"] {
                if let Some(value) = rendered.body.get(key) {
                    result["input_message_content"][key] = value.clone();
                }
            }
        }
        if let Some(markup) = rendered.body.get("reply_markup") {
            result["reply_markup"] = markup.clone();
        }
        Ok(result)
    }
}
pub fn validate_buttons(buttons: &[Vec<Value>]) -> Result<()> {
    if buttons.len() > 20 || buttons.iter().any(|r| r.len() > 8) {
        bail!("按鈕過多。");
    }
    for button in buttons.iter().flatten() {
        let text = button["text"].as_str().unwrap_or("");
        if text.is_empty() || text.chars().count() > 64 {
            bail!("按鈕標題無效。");
        }
        let url = button["url"].as_str();
        let callback = button["callback_data"].as_str();
        if url.is_some() == callback.is_some() {
            bail!("每個按鈕必須指定一個連結或回呼。");
        }
        if let Some(url) = url {
            let parsed = url::Url::parse(url)?;
            if !matches!(parsed.scheme(), "https" | "http" | "tg") {
                bail!("不支援的按鈕連結。");
            }
        }
        if let Some(data) = callback
            && (data.is_empty() || data.len() > 64)
        {
            bail!("按鈕回呼長度無效。");
        }
    }
    Ok(())
}
pub fn parse_buttons(text: &str) -> Result<Vec<Vec<Value>>> {
    let rows = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            line.split(if line.contains("&&") { "&&" } else { "|" })
                .map(|entry| {
                    let entry = entry.trim();
                    let url_at = ["https://", "http://", "tg://"]
                        .iter()
                        .filter_map(|scheme| entry.find(scheme))
                        .min()
                        .ok_or_else(|| anyhow::anyhow!("按鈕格式：標題 - https://網址。"))?;
                    let prefix = entry[..url_at].trim_end();
                    let mut label = prefix
                        .strip_suffix('-')
                        .ok_or_else(|| anyhow::anyhow!("按鈕格式：標題 - https://網址。"))?
                        .trim();
                    let mut button = json!({"url":entry[url_at..].trim()});
                    if let Some((color, rest)) = label.split_once('-') {
                        let style = match color.trim() {
                            "紅" | "紅色" | "红" | "红色" | "red" => Some("danger"),
                            "綠" | "綠色" | "绿" | "绿色" | "green" => Some("success"),
                            "藍" | "藍色" | "蓝" | "蓝色" | "blue" => Some("primary"),
                            // 無色 (10-29): no color, not even the deployment's.
                            "無色" | "无色" | "plain" => Some(crate::bot::style::PLAIN),
                            _ => None,
                        };
                        if let Some(style) = style {
                            button["style"] = json!(style);
                            label = rest.trim();
                        }
                    }
                    if let Some((icon, rest)) = label.split_once('-') {
                        let icon = icon.trim();
                        if icon.len() >= 5 && icon.bytes().all(|b| b.is_ascii_digit()) {
                            button["icon_custom_emoji_id"] = json!(icon);
                            label = rest.trim();
                        }
                    }
                    button["text"] = json!(label);
                    Ok(button)
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    validate_buttons(&rows)?;
    Ok(rows)
}

pub fn parse_buttons_message(message: &Message) -> Result<Vec<Vec<Value>>> {
    let mut text = message.text();
    if text.trim() == "-" {
        return Ok(vec![]);
    }
    let entities = if message.text.is_some() {
        &message.entities
    } else {
        &message.caption_entities
    };
    let mut replacements = vec![];
    for entity in entities.iter().filter(|e| e["type"] == "custom_emoji") {
        let offset = entity["offset"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("表情範圍無效。"))? as usize;
        let length = entity["length"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("表情範圍無效。"))? as usize;
        let id = entity["custom_emoji_id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("表情識別碼無效。"))?;
        let mut boundaries = std::collections::BTreeMap::new();
        let mut units = 0;
        for (index, c) in text.char_indices() {
            boundaries.insert(units, index);
            units += c.len_utf16();
        }
        boundaries.insert(units, text.len());
        let begin = *boundaries
            .get(&offset)
            .ok_or_else(|| anyhow::anyhow!("表情範圍無效。"))?;
        let end = *boundaries
            .get(
                &offset
                    .checked_add(length)
                    .ok_or_else(|| anyhow::anyhow!("表情範圍無效。"))?,
            )
            .ok_or_else(|| anyhow::anyhow!("表情範圍無效。"))?;
        replacements.push((begin, end, id));
    }
    replacements.sort_by_key(|r| std::cmp::Reverse(r.0));
    let mut prior = text.len();
    for (start, end, id) in replacements {
        if end > prior {
            bail!("表情範圍重疊。");
        }
        text.replace_range(start..end, id);
        prior = start;
    }
    parse_buttons(&text)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Welcome {
    pub enabled: bool,
    pub content: Content,
    pub delete_previous: bool,
    pub delete_after: i64,
    pub last_message_id: Option<i64>,
    /// 「@ 新成員」 (10-03, the owner: 歡迎詞要 @ 進來的人的帳號): the welcome
    /// opens with the newcomer's `{AT}` unless its text already places them
    /// (`MENTIONS`). On unless a group turns it off, a welcome saved before
    /// too (the user: 預設開啟).
    pub mention: bool,
}
impl Default for Welcome {
    fn default() -> Self {
        Self {
            enabled: false,
            content: Content::default(),
            delete_previous: false,
            delete_after: 0,
            last_message_id: None,
            mention: true,
        }
    }
}
/// What a welcome's text holds when it places the newcomer itself.
const MENTIONS: [&str; 3] = ["{AT}", "{MENTION}", "@{USERNAME}"];
impl Welcome {
    /// The welcome for `user`, opening with their `{AT}` while `mention` is on
    /// and the text does not place them. A sticker or a round video shows no
    /// caption and goes as it is; so does a welcome with no room left for
    /// the name within the platform's length.
    pub fn render(&self, chat: i64, user: Option<&User>, title: &str) -> Result<Effect> {
        let content = &self.content;
        let captioned = !matches!(
            content.media_kind.as_deref(),
            Some("sticker" | "video_note")
        );
        // Nothing set yet is still refused below, as before.
        let set = !content.text.is_empty() || content.file_id.is_some();
        if self.mention
            && user.is_some()
            && set
            && captioned
            && !MENTIONS.iter().any(|key| content.text.contains(key))
        {
            let lead = if content.text.is_empty() {
                "{AT}"
            } else {
                "{AT} "
            };
            let shift = lead.encode_utf16().count() as u64;
            let mut opening = content.clone();
            opening.text = format!("{lead}{}", content.text);
            for entity in &mut opening.entities {
                if let Some(offset) = entity["offset"].as_u64() {
                    entity["offset"] = json!(offset + shift);
                }
            }
            if let Ok(effect) = opening.render(chat, user, title) {
                return Ok(effect);
            }
        }
        content.render(chat, user, title)
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyword {
    pub id: String,
    pub enabled: bool,
    pub keywords: Vec<String>,
    pub exact: bool,
    pub case_sensitive: bool,
    pub content: Content,
}
pub fn keyword_match<'a>(text: &str, rules: &'a [Keyword]) -> Option<&'a Keyword> {
    rules.iter().find(|r| {
        r.enabled
            && r.keywords.iter().any(|word| {
                if word.is_empty() {
                    return false;
                };
                let (text, word) = if r.case_sensitive {
                    (text.to_owned(), word.clone())
                } else {
                    (text.to_lowercase(), word.to_lowercase())
                };
                if r.exact {
                    text == word
                } else {
                    text.contains(&word)
                }
            })
    })
}
/// Keyword replies as a whole: on/off, when a reply is deleted, and whether a
/// new reply deletes the previous one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KeywordReplies {
    pub enabled: bool,
    pub delete_after: i64,
    pub delete_previous: bool,
}
impl Default for KeywordReplies {
    fn default() -> Self {
        Self {
            enabled: true,
            delete_after: 0,
            delete_previous: false,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoButtons {
    pub enabled: bool,
    pub buttons: Vec<Vec<Value>>,
}
/// Media kinds as the platform reports them (`Message::media`), in the order
/// the settings page offers them. Whatever was uploaded, a video arrives as
/// MP4 and a GIF as an MP4 animation, so groups pick kinds, not file formats.
pub const MEDIA_KINDS: [&str; 8] = [
    "video",
    "animation",
    "photo",
    "sticker",
    "document",
    "voice",
    "video_note",
    "audio",
];
/// The media kind a typed or stored name means: a kind, a file format or a
/// plain name ("MP4", "gif", "圖片"); `None` for anything else.
pub fn media_kind(name: &str) -> Option<&'static str> {
    let name = name.trim().trim_start_matches('.').to_lowercase();
    Some(match name.as_str() {
        "video" | "mp4" | "mov" | "影片" | "視頻" | "视频" => "video",
        "animation" | "gif" | "動圖" | "动图" | "動畫" | "动画" => "animation",
        "photo" | "jpg" | "jpeg" | "png" | "圖片" | "图片" | "照片" => "photo",
        "sticker" | "貼紙" | "贴纸" | "貼圖" | "贴图" => "sticker",
        "document" | "file" | "檔案" | "文件" => "document",
        "voice" | "語音" | "语音" => "voice",
        "video_note" | "圓形影片" | "圆形视频" => "video_note",
        "audio" | "mp3" | "音樂" | "音乐" | "音訊" | "音频" => "audio",
        _ => return None,
    })
}
/// The system messages 自動刪除 tells apart (09-27, as on the reference page):
/// (settings field, its message key or keys).
pub const SERVICE_KINDS: [(&str, &[&str]); 6] = [
    ("join", &["new_chat_members"]),
    ("leave", &["left_chat_member"]),
    ("boost", &["boost_added"]),
    ("pin", &["pinned_message"]),
    ("photo", &["new_chat_photo", "delete_chat_photo"]),
    ("title", &["new_chat_title"]),
];
/// How long /link's answer stays in the group while 邀請連結訊息 is on and
/// no time was set.
pub const INVITE_LINK_SECONDS: i64 = 300;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DeleteSettings {
    /// The single switch from before 09-27: every kind not set on its own
    /// follows it.
    pub service: bool,
    pub join: Option<bool>,
    pub leave: Option<bool>,
    pub boost: Option<bool>,
    pub pin: Option<bool>,
    pub photo: Option<bool>,
    pub title: Option<bool>,
    /// 邀請連結訊息 (10-01): /link's answer in a group goes after
    /// `invite_link_after` seconds; off keeps it. Not a system message, so
    /// the old single switch leaves it alone; on unless turned off, as the
    /// answer always went before.
    pub invite_link: bool,
    /// Typed to the second on the page; five minutes, as before, until set.
    pub invite_link_after: i64,
    /// 刪除已編輯訊息 (1.1 補六十一, 10-28): a member's message goes at once,
    /// without a word, once they change it (`moderation::edited`). Off
    /// unless turned on.
    pub edited: bool,
    pub media_after: i64,
    /// The kinds media deletion covers (names as `media_kind` reads them);
    /// empty, as saved before 09-26, covers every kind.
    pub media_kinds: Vec<String>,
}
impl Default for DeleteSettings {
    /// Videos and GIFs, what groups asked to clear (09-26).
    fn default() -> Self {
        Self {
            service: false,
            join: None,
            leave: None,
            boost: None,
            pin: None,
            photo: None,
            title: None,
            invite_link: true,
            invite_link_after: INVITE_LINK_SECONDS,
            edited: false,
            media_after: 0,
            media_kinds: vec!["video".into(), "animation".into()],
        }
    }
}
impl DeleteSettings {
    /// Whether a system message of this kind (a field of SERVICE_KINDS) goes.
    pub fn removes_kind(&self, kind: &str) -> bool {
        let own = match kind {
            "join" => self.join,
            "leave" => self.leave,
            "boost" => self.boost,
            "pin" => self.pin,
            "photo" => self.photo,
            "title" => self.title,
            _ => None,
        };
        own.unwrap_or(self.service)
    }
    /// Whether this system message goes (one of another kind follows the old
    /// single switch).
    pub fn removes(&self, message: &super::super::model::Message) -> bool {
        let kind = SERVICE_KINDS
            .iter()
            .find(|(_, keys)| {
                keys.iter().any(|k| {
                    if *k == "new_chat_members" {
                        !message.new_chat_members.is_empty()
                    } else {
                        message.extra.contains_key(*k)
                    }
                })
            })
            .map_or("", |(kind, _)| kind);
        self.removes_kind(kind)
    }
    /// Whether media deletion covers `kind` (a kind from `Message::media`).
    pub fn covers(&self, kind: &str) -> bool {
        self.media_kinds.is_empty() || self.media_kinds.iter().any(|k| media_kind(k) == Some(kind))
    }
    /// Whether media deletion covers this message: its kind, or for a photo
    /// or video sent as a file, that kind too (09-29).
    pub fn covers_message(&self, message: &super::super::model::Message) -> bool {
        message.media().is_some_and(|(kind, _)| self.covers(kind))
            || message.file_media().is_some_and(|kind| self.covers(kind))
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Toggle {
    pub enabled: bool,
    pub open_word: String,
    pub close_word: String,
    pub open_notice: Option<Content>,
    pub close_notice: Option<Content>,
}
