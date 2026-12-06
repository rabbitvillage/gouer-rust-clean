//! One color for every button (10-16, 客製-20261016-1911): requests leave for
//! Telegram with each inline button green unless it already has a color, and
//! the deployment can pick blue, red or none.
use axum::{Router, body::Bytes, extract::State, routing::post};
use gouer::bot::{
    api::{BotApi, Telegram},
    style,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn the_deployment_names_the_color() {
    assert_eq!(style::named(None), Some("success"));
    assert_eq!(style::named(Some("")), Some("success"));
    assert_eq!(style::named(Some("success")), Some("success"));
    assert_eq!(style::named(Some("green")), Some("success"));
    assert_eq!(style::named(Some("primary")), Some("primary"));
    assert_eq!(style::named(Some("blue")), Some("primary"));
    assert_eq!(style::named(Some("danger")), Some("danger"));
    assert_eq!(style::named(Some("red")), Some("danger"));
    assert_eq!(style::named(Some("off")), None);
    assert_eq!(style::named(Some(" off ")), None);
    assert_eq!(style::named(Some("false")), None);
}

#[test]
fn every_button_gets_the_color_unless_it_has_one() {
    let mut body = json!({
        "chat_id": 1,
        "text": "群组详情",
        "reply_markup": {"inline_keyboard": [
            [
                {"text":"群名片","callback_data":"m:1:card","icon_custom_emoji_id":"6059834826112901364"},
                {"text":"官网","url":"https://example.com"}
            ],
            [{"text":"验证","web_app":{"url":"https://verify.example.com"}}],
            [{"text":"红色按钮","url":"https://example.com/red","style":"danger"}],
            [{"text":"复制","copy_text":{"text":"abc"}}]
        ]}
    });
    style::paint(&mut body, "success");
    let rows = body["reply_markup"]["inline_keyboard"].as_array().unwrap();
    assert_eq!(rows[0][0]["style"], "success");
    assert_eq!(rows[0][0]["icon_custom_emoji_id"], "6059834826112901364");
    assert_eq!(rows[0][0]["callback_data"], "m:1:card");
    assert_eq!(rows[0][1]["style"], "success");
    assert_eq!(rows[1][0]["style"], "success");
    // An administrator's own color for a custom button stays.
    assert_eq!(rows[2][0]["style"], "danger");
    assert_eq!(rows[3][0]["style"], "success");
    // Nothing else in the request changes.
    assert_eq!(body["text"], "群组详情");
    assert_eq!(rows[0][0]["text"], "群名片");
}

#[test]
fn inline_query_results_and_bodies_without_buttons() {
    let mut answer = json!({
        "inline_query_id": "q",
        "results": [
            {"type":"article","id":"a","reply_markup":{"inline_keyboard":[[{"text":"打开","url":"https://example.com"}]]}},
            {"type":"article","id":"b"}
        ]
    });
    style::paint(&mut answer, "primary");
    assert_eq!(
        answer["results"][0]["reply_markup"]["inline_keyboard"][0][0]["style"],
        "primary"
    );
    assert!(answer["results"][1].get("reply_markup").is_none());

    for original in [
        json!({"chat_id":1,"text":"hi"}),
        json!({"chat_id":1,"message_id":2,"reply_markup":{"inline_keyboard":[]}}),
        json!({"chat_id":1,"reply_markup":{"remove_keyboard":true}}),
        json!({"chat_id":1,"reply_markup":"not an object"}),
        json!("not an object"),
    ] {
        let mut body = original.clone();
        style::paint(&mut body, "success");
        assert_eq!(body, original);
    }
}

/// Each request the stand-in platform was sent: its path and body.
type Seen = Arc<Mutex<Vec<(String, Bytes)>>>;

/// A stand-in for the Bot API that keeps each request body it is sent.
async fn platform() -> (String, Seen) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/{*path}",
            post(
                |State(seen): State<Seen>, uri: axum::http::Uri, body: Bytes| async move {
                    seen.lock().unwrap().push((uri.path().to_owned(), body));
                    axum::Json(json!({"ok":true,"result":{"message_id":7}}))
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}"), seen)
}

/// What the deployment would paint with; these tests expect the default.
fn deployment_default() -> bool {
    std::env::var_os("GOUER_BUTTON_STYLE").is_none()
}

#[tokio::test]
async fn sent_messages_carry_green_buttons() {
    assert!(deployment_default(), "unset GOUER_BUTTON_STYLE to run this");
    let (base, seen) = platform().await;
    let api = Telegram::new(&base, "123456:test-token-not-real-0000").unwrap();
    api.call(
        "sendMessage",
        json!({"chat_id":1,"text":"菜单","reply_markup":{"inline_keyboard":[
            [{"text":"群名片","callback_data":"m:1:card"},{"text":"« 返回","callback_data":"home"}],
            [{"text":"红色按钮","url":"https://example.com","style":"danger"}]
        ]}}),
    )
    .await
    .unwrap();
    api.call("editMessageReplyMarkup", json!({"chat_id":1,"message_id":7,"reply_markup":{"inline_keyboard":[[{"text":"✅ 保持排队","callback_data":"fg:keep"}]]}}))
        .await
        .unwrap();
    api.call("deleteMessage", json!({"chat_id":1,"message_id":7}))
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].0.ends_with("/sendMessage"));
    let sent: Value = serde_json::from_slice(&seen[0].1).unwrap();
    let rows = &sent["reply_markup"]["inline_keyboard"];
    assert_eq!(rows[0][0]["style"], "success");
    assert_eq!(rows[0][1]["style"], "success");
    assert_eq!(rows[1][0]["style"], "danger");
    assert_eq!(sent["text"], "菜单");
    let edited: Value = serde_json::from_slice(&seen[1].1).unwrap();
    assert_eq!(
        edited["reply_markup"]["inline_keyboard"][0][0]["style"],
        "success"
    );
    let deleted: Value = serde_json::from_slice(&seen[2].1).unwrap();
    assert_eq!(deleted, json!({"chat_id":1,"message_id":7}));
}

#[tokio::test]
async fn uploaded_media_carry_green_buttons() {
    assert!(deployment_default(), "unset GOUER_BUTTON_STYLE to run this");
    let (base, seen) = platform().await;
    let api = Telegram::new(&base, "123456:test-token-not-real-0000").unwrap();
    api.upload(
        "sendPhoto",
        "photo",
        vec![0x89, b'P', b'N', b'G'],
        "card.png",
        json!({"chat_id":1,"caption":"名片","reply_markup":{"inline_keyboard":[[{"text":"打开","url":"https://example.com"}]]}}),
    )
    .await
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].0.ends_with("/sendPhoto"));
    let form = String::from_utf8_lossy(&seen[0].1);
    let markup = form
        .split("name=\"reply_markup\"")
        .nth(1)
        .and_then(|part| part.split("\r\n\r\n").nth(1))
        .and_then(|value| value.split("\r\n").next())
        .expect("reply_markup field");
    let markup: Value = serde_json::from_str(markup).unwrap();
    assert_eq!(markup["inline_keyboard"][0][0]["style"], "success");
    assert_eq!(markup["inline_keyboard"][0][0]["text"], "打开");
}

/// 逐顆按鈕顏色 (10-20): the owners' color for one button goes out with the
/// request (that bot's only); the rest keep the deployment's.
#[tokio::test]
async fn an_owners_color_for_one_button_reaches_telegram() {
    assert!(deployment_default(), "unset GOUER_BUTTON_STYLE to run this");
    let (base, seen) = platform().await;
    let api = Telegram::new(&base, "910501:test-token-not-real-0000").unwrap();
    style::set_chosen(
        910501,
        std::collections::HashMap::from([
            ("cb:m:#:card".to_owned(), style::Choice::Color("danger")),
            ("cb:home".to_owned(), style::Choice::Plain),
        ]),
    );
    api.call(
        "sendMessage",
        json!({"chat_id":1,"text":"菜单","reply_markup":{"inline_keyboard":[
            [{"text":"群名片","callback_data":"m:-1009:card"},{"text":"« 返回","callback_data":"home"}],
            [{"text":"其他","callback_data":"other"}]
        ]}}),
    )
    .await
    .unwrap();
    let other = Telegram::new(&base, "910502:test-token-not-real-0000").unwrap();
    other
        .call(
            "sendMessage",
            json!({"chat_id":1,"text":"菜单","reply_markup":{"inline_keyboard":[[{"text":"群名片","callback_data":"m:-1009:card"}]]}}),
        )
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    let sent: Value = serde_json::from_slice(&seen[0].1).unwrap();
    let rows = &sent["reply_markup"]["inline_keyboard"];
    assert_eq!(rows[0][0]["style"], "danger");
    assert!(rows[0][1].get("style").is_none());
    assert_eq!(rows[1][0]["style"], "success");
    let theirs: Value = serde_json::from_slice(&seen[1].1).unwrap();
    assert_eq!(
        theirs["reply_markup"]["inline_keyboard"][0][0]["style"],
        "success"
    );
}

/// 按鈕顏色預覽 (10-26): a request painted already leaves as it is, the
/// buttons left without a color included, and the mark does not reach
/// Telegram.
#[tokio::test]
async fn a_painted_request_is_not_painted_again() {
    let (base, seen) = platform().await;
    let api = Telegram::new(&base, "123456:test-token-not-real-0000").unwrap();
    api.call(
        "sendMessage",
        json!({"chat_id":1,"text":"预览","gouer_painted":true,"reply_markup":{"inline_keyboard":[
            [{"text":"无色","callback_data":"stylepv"},{"text":"红","callback_data":"stylepv","style":"danger"}]
        ]}}),
    )
    .await
    .unwrap();
    let seen = seen.lock().unwrap();
    let sent: Value = serde_json::from_slice(&seen[0].1).unwrap();
    assert!(sent.get(style::PAINTED).is_none(), "{sent}");
    let row = &sent["reply_markup"]["inline_keyboard"][0];
    assert!(row[0].get("style").is_none(), "{sent}");
    assert_eq!(row[1]["style"], "danger");
}

#[test]
fn buttons_are_counted_with_their_colors() {
    let body = json!({"reply_markup":{"inline_keyboard":[
        [{"text":"a","callback_data":"x","style":"success"},{"text":"b","callback_data":"y"}],
        [{"text":"c","url":"https://example.com","style":"danger"}]
    ]}});
    assert_eq!(style::count(&body), (3, 2));
    assert_eq!(style::count(&json!({"text":"hi"})), (0, 0));
}

/// 自訂消息的按鈕顏色 (10-29): a color written before a custom button's
/// title — 紅／綠／藍, and 無色 for none at all — survives the web page's
/// round trip through the text the bot reads, and 無色 leaves as no color.
#[test]
fn custom_message_buttons_keep_their_color() {
    use gouer::content::message::parse_buttons;
    use gouer::dashboard::api::settings::buttons_text;
    let rows = parse_buttons(
        "红色-立即报名 - https://t.me/a | 无色-说明 - https://t.me/b\n蓝-频道 - https://t.me/c | 群组 - https://t.me/d",
    )
    .unwrap();
    assert_eq!(rows[0][0]["style"], "danger");
    assert_eq!(rows[0][0]["text"], "立即报名");
    assert_eq!(rows[0][1]["style"], style::PLAIN);
    assert_eq!(rows[0][1]["text"], "说明");
    assert_eq!(rows[1][0]["style"], "primary");
    assert!(rows[1][1].get("style").is_none());

    // What the web page saves comes back the same.
    let web = vec![
        json!([{"text":"立即报名","url":"https://t.me/a","style":"danger"},{"text":"说明","url":"https://t.me/b","style":"none"}]),
        json!([{"text":"频道","url":"https://t.me/c","style":"success"},{"text":"群组","url":"https://t.me/d"}]),
    ];
    let text = buttons_text(&web).unwrap();
    let back = parse_buttons(&text).unwrap();
    assert_eq!(back[0][0]["style"], "danger");
    assert_eq!(back[0][1]["style"], "none");
    assert_eq!(back[1][0]["style"], "success");
    assert!(back[1][1].get("style").is_none());
    assert_eq!(back[0][1]["text"], "说明");

    // Leaving for Telegram: 無色 is taken out and not given the default.
    let mut body = json!({"reply_markup":{"inline_keyboard": back}});
    style::paint(&mut body, "success");
    let keys = &body["reply_markup"]["inline_keyboard"];
    assert_eq!(keys[0][0]["style"], "danger");
    assert!(keys[0][1].get("style").is_none(), "{body}");
    assert_eq!(keys[1][1]["style"], "success");
}
