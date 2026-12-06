//! Premium ("member") emoji (A5): menu buttons carry `icon_custom_emoji_id` and
//! panel headers use `<tg-emoji>` so they animate like the reference bot. The
//! ids come from that bot's public set (assets/emoji.json). Sending them needs
//! the bot owner to hold Telegram Premium; `GOUER_PREMIUM_EMOJI=off` disables
//! them wholesale, and the runtime strips them and resends once if the platform
//! rejects a message (see `strip_effect`).
use serde_json::{Value, json};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Debug)]
pub struct Entry {
    pub emoji: &'static str,
    pub id: Option<&'static str>,
}
fn table() -> &'static HashMap<&'static str, Entry> {
    static TABLE: OnceLock<HashMap<&'static str, Entry>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let raw: &'static Value = Box::leak(Box::new(
            serde_json::from_str::<Value>(include_str!("../../assets/emoji.json"))
                .expect("checked-in emoji table"),
        ));
        raw.as_object()
            .expect("emoji table object")
            .iter()
            .map(|(key, v)| {
                (
                    key.as_str(),
                    Entry {
                        emoji: v["emoji"].as_str().unwrap_or(""),
                        id: v["id"].as_str(),
                    },
                )
            })
            .collect()
    })
}
/// Deployment switch; on unless GOUER_PREMIUM_EMOJI=off.
pub fn enabled() -> bool {
    !matches!(
        std::env::var("GOUER_PREMIUM_EMOJI").as_deref(),
        Ok("off" | "0" | "false")
    )
}
pub fn entry(key: &str) -> Option<&'static Entry> {
    table().get(key)
}
/// Inline HTML for message text.
pub fn text_with(key: &str, premium: bool) -> String {
    match entry(key) {
        Some(Entry {
            emoji,
            id: Some(id),
        }) if premium => format!("<tg-emoji emoji-id=\"{id}\">{emoji}</tg-emoji>"),
        Some(e) => e.emoji.to_owned(),
        None => String::new(),
    }
}
pub fn text(key: &str) -> String {
    text_with(key, enabled())
}
/// An inline button whose icon is the premium emoji when available, else the
/// glyph in front of the label.
pub fn button_with(
    key: &str,
    label: impl Into<String>,
    data: impl Into<String>,
    premium: bool,
) -> Value {
    let label = label.into();
    match entry(key) {
        Some(Entry { id: Some(id), .. }) if premium => {
            json!({"text":label,"callback_data":data.into(),"icon_custom_emoji_id":id})
        }
        Some(e) => json!({"text":format!("{} {label}", e.emoji),"callback_data":data.into()}),
        None => json!({"text":label,"callback_data":data.into()}),
    }
}
pub fn button(key: &str, label: impl Into<String>, data: impl Into<String>) -> Value {
    button_with(key, label, data, enabled())
}
/// The plain glyphs settings pages put in front of their action buttons, and
/// the table key whose premium emoji stands for each (09-29 R27). A glyph not
/// listed has no fitting premium emoji yet and stays as it is.
pub const GLYPHS: [(&str, &str); 14] = [
    ("✏️", "edit"),
    ("⚙", "manage"),
    ("🗑", "remove"),
    ("👥", "information"),
    ("🔗", "autobutton"),
    ("👁", "preview"),
    ("🌐", "language"),
    ("🧹", "delete"),
    ("💬", "keywords"),
    ("⊕", "add"),
    ("↻", "refresh"),
    ("🎁", "lotteries"),
    ("📢", "ads"),
    ("📋", "list"),
];
/// An action button led by `glyph`: the premium emoji standing for it when
/// there is one, else the glyph in front of the label exactly as before.
pub fn glyph_button_with(
    glyph: &str,
    label: &str,
    data: impl Into<String>,
    premium: bool,
) -> Value {
    let id = GLYPHS
        .iter()
        .find(|(g, _)| *g == glyph)
        .and_then(|(_, key)| entry(key)?.id);
    match id {
        Some(id) if premium => {
            json!({"text":label,"callback_data":data.into(),"icon_custom_emoji_id":id})
        }
        _ => json!({"text":format!("{glyph} {label}"),"callback_data":data.into()}),
    }
}
pub fn glyph_button(glyph: &str, label: &str, data: impl Into<String>) -> Value {
    glyph_button_with(glyph, label, data, enabled())
}
fn glyph_for(id: &str) -> Option<&'static str> {
    table().values().find(|e| e.id == Some(id)).map(|e| e.emoji)
}
/// Whether a request body carries premium emoji: button icons, tg-emoji tags,
/// or (10-04, the start screen's own text) `custom_emoji` entities.
pub fn has_premium(body: &Value) -> bool {
    let text = body["text"].as_str().unwrap_or("");
    let caption = body["caption"].as_str().unwrap_or("");
    text.contains("<tg-emoji")
        || caption.contains("<tg-emoji")
        || buttons(body).any(|b| b.get("icon_custom_emoji_id").is_some())
        || ENTITY_FIELDS.iter().any(|field| {
            body[*field]
                .as_array()
                .is_some_and(|entities| entities.iter().any(custom_emoji))
        })
}
/// Where a request carries its text's formatting.
const ENTITY_FIELDS: [&str; 2] = ["entities", "caption_entities"];
fn custom_emoji(entity: &Value) -> bool {
    entity["type"] == "custom_emoji"
}
fn buttons(body: &Value) -> impl Iterator<Item = &Value> {
    body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.as_array())
        .flatten()
}
fn strip_tags(text: &str) -> String {
    // <tg-emoji emoji-id="…">X</tg-emoji> -> X
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<tg-emoji") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(close) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        let inner = &after[close + 1..];
        let Some(end) = inner.find("</tg-emoji>") else {
            out.push_str(inner);
            return out;
        };
        out.push_str(&inner[..end]);
        rest = &inner[end + "</tg-emoji>".len()..];
    }
    out.push_str(rest);
    out
}
/// The same request without premium emoji: icons become leading glyphs, tags
/// become their fallback text, and `custom_emoji` entities go (the plain
/// emoji they stood on stays in the text). Used for the one-shot resend
/// after a rejection.
pub fn strip_effect(body: &Value) -> Value {
    let mut body = body.clone();
    for field in ["text", "caption"] {
        if let Some(t) = body[field].as_str() {
            let stripped = strip_tags(t);
            body[field] = json!(stripped);
        }
    }
    for field in ENTITY_FIELDS {
        if let Some(entities) = body[field].as_array_mut() {
            entities.retain(|entity| !custom_emoji(entity));
        }
    }
    if let Some(rows) = body["reply_markup"]["inline_keyboard"].as_array_mut() {
        for row in rows.iter_mut() {
            if let Some(cells) = row.as_array_mut() {
                for cell in cells.iter_mut() {
                    let icon = cell
                        .as_object_mut()
                        .and_then(|o| o.remove("icon_custom_emoji_id"))
                        .and_then(|v| v.as_str().map(str::to_owned));
                    if let Some(icon) = icon
                        && let Some(glyph) = glyph_for(&icon)
                    {
                        let label = cell["text"].as_str().unwrap_or("").to_owned();
                        cell["text"] = json!(format!("{glyph} {label}"));
                    }
                }
            }
        }
    }
    body
}
