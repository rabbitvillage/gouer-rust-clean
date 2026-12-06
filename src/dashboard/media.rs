//! Files on the page (網頁後台, 10-20): a file sent there reaches the bot as
//! the same file sent in Telegram (`send_as`), and a file the bot shows is
//! fetched for the signed-in person only (`serve`).
use crate::bot::engine::Engine;
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

/// The largest file fetched from Telegram for the page (the Bot API's own
/// download limit).
pub const DOWNLOAD_MAX: usize = 20 * 1024 * 1024;

/// How each kind of file is sent: the method, its field, and the field the
/// platform's message names the file in.
fn method_of(kind: &str) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        "photo" => ("sendPhoto", "photo"),
        "video" => ("sendVideo", "video"),
        "animation" => ("sendAnimation", "animation"),
        "audio" => ("sendAudio", "audio"),
        "voice" => ("sendVoice", "voice"),
        "document" => ("sendDocument", "document"),
        _ => return None,
    })
}
/// A file name the platform takes: its own letters, digits and a few signs,
/// and an extension.
fn file_name(name: &str, kind: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !"/\\\"'<>:|?*".contains(*c))
        .take(80)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || !cleaned.contains('.') {
        let extension = match kind {
            "photo" => "jpg",
            "video" | "animation" => "mp4",
            "audio" => "mp3",
            "voice" => "ogg",
            _ => "bin",
        };
        format!("file.{extension}")
    } else {
        cleaned.to_owned()
    }
}
/// Send a file from the page into the person's private chat, quietly, and
/// take it out again: what the platform answered names the file the way a
/// file sent by the person would (`(field, file)`), for the bot to take as
/// their input. The bot cannot keep a file any other way.
pub async fn send_as(
    engine: &Engine,
    user: i64,
    kind: &str,
    name: &str,
    bytes: Vec<u8>,
) -> Result<(String, Value)> {
    let (method, field) = method_of(kind).context("unknown file kind")?;
    let sent = engine
        .api
        .upload(
            method,
            field,
            bytes,
            &file_name(name, kind),
            json!({"chat_id": user, "disable_notification": true, "protect_content": false}),
        )
        .await
        .map_err(|e| anyhow::anyhow!("upload refused: {e}"))?;
    if let Some(id) = sent["message_id"].as_i64() {
        let _ = engine
            .api
            .call("deleteMessage", json!({"chat_id": user, "message_id": id}))
            .await;
    }
    // A picture may come back as another kind (a GIF as an animation, a
    // file Telegram took for a video): whichever the message has.
    for found in [
        "photo",
        "video",
        "animation",
        "audio",
        "voice",
        "document",
        "sticker",
    ] {
        if let Some(file) = sent.get(found).filter(|f| !f.is_null()) {
            return Ok((found.to_owned(), file.clone()));
        }
    }
    bail!("the platform's answer names no file")
}
/// `x-dashboard-caption`: URL-safe base64 of `{"caption": "…",
/// "entities": […]}`.
pub fn caption_header(value: &str) -> Option<(String, Vec<Value>)> {
    let bytes = URL_SAFE_NO_PAD
        .decode(value.trim().trim_end_matches('='))
        .ok()?;
    let body: Value = serde_json::from_slice(&bytes).ok()?;
    Some((
        body["caption"].as_str().unwrap_or("").to_owned(),
        body["entities"].as_array().cloned().unwrap_or_default(),
    ))
}
/// What a file is by its first bytes, and whether the browser may show it
/// in the page; anything else is only downloaded.
pub fn sniff(bytes: &[u8]) -> (&'static str, &'static str, bool) {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(&[0xFF, 0xD8, 0xFF]) {
        ("image/jpeg", "jpg", true)
    } else if starts(b"\x89PNG\r\n\x1a\n") {
        ("image/png", "png", true)
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        ("image/gif", "gif", true)
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ("image/webp", "webp", true)
    } else if bytes.len() > 12 && &bytes[4..8] == b"ftyp" {
        ("video/mp4", "mp4", true)
    } else if starts(&[0x1A, 0x45, 0xDF, 0xA3]) {
        ("video/webm", "webm", true)
    } else if starts(b"OggS") {
        ("audio/ogg", "ogg", true)
    } else if starts(b"ID3") || (bytes.len() > 1 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0) {
        ("audio/mpeg", "mp3", true)
    } else if starts(b"%PDF") {
        ("application/pdf", "pdf", false)
    } else {
        ("application/octet-stream", "bin", false)
    }
}
/// A file for the page: shown in it when it is a picture, a video or a
/// sound, otherwise downloaded under `name`; never run as anything.
pub fn serve(bytes: &[u8], name: &str) -> Response {
    let (mime, extension, inline) = sniff(bytes);
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
        .take(80)
        .collect();
    let name = if name.is_empty() || name == "file" {
        format!("file.{extension}")
    } else {
        name
    };
    let disposition = format!(
        "{}; filename=\"{name}\"",
        if inline { "inline" } else { "attachment" }
    );
    let mut response = (StatusCode::OK, bytes.to_vec()).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    response
}
