//! 入群歡迎 (10-03, the owner's list for the Dutch host): the text and the
//! media are sent apart and each leaves the other as it was (「文字要和圖片
//! 分開上傳，方便單獨修改」), and the welcome opens with the newcomer's @
//! (「歡迎詞要 @ 進來的人的帳號」) unless the group turns that off or places
//! the newcomer in the text itself.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::{
        message::{Content, Welcome},
        welcome,
    },
    db::Database,
    model::{Effect, Update, User},
};
use serde_json::{Value, json};
use std::sync::Arc;

const CHAT: i64 = -1001;
const ADMIN: i64 = 2;
const AT: i64 = 1_800_000_000;

struct Api;
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"兔測"}),
            "getChatMember" if body["user_id"] == ADMIN => {
                json!({"status":"creator","user":{"id":ADMIN,"first_name":"Admin"}})
            }
            "getChatMember" => {
                json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
            }
            "getChatMemberCount" => json!(12),
            "editMessageText" | "sendMessage" => {
                json!({"message_id":50,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn upload(
        &self,
        method: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.call(method, body).await
    }
}
async fn setup() -> Result<Engine> {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let e = Engine {
        db,
        api: Arc::new(Api),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, ADMIN).await?;
    // The administrator reads Simplified, as the owner's deployment does.
    e.db.save_user(
        &e.tenant,
        &User {
            id: ADMIN,
            first_name: "Admin".into(),
            ..Default::default()
        },
    )
    .await?;
    e.db.set_preferences(&e.tenant, ADMIN, "zh-CN", "Asia/Shanghai")
        .await?;
    Ok(e)
}
/// The administrator presses a key of the welcome page, in private chat.
fn press(data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":1,"callback_query":{"id":"cb","data":data,
        "from":{"id":ADMIN,"first_name":"Admin"},
        "message":{"message_id":11,"date":AT,"chat":{"id":ADMIN,"type":"private"},
            "from":{"id":99,"is_bot":true},"text":"menu"}}}),
    )
    .unwrap()
}
/// What the administrator sends to an open prompt; `extra` is merged in
/// (a photo, a caption, entities).
fn send(extra: Value) -> Update {
    let mut message = json!({"message_id":2,"date":AT,"chat":{"id":ADMIN,"type":"private"},
        "from":{"id":ADMIN,"first_name":"Admin"}});
    for (key, value) in extra.as_object().unwrap() {
        message[key] = value.clone();
    }
    serde_json::from_value(json!({"update_id":2,"message":message})).unwrap()
}
fn photo(file: &str) -> Value {
    json!({"photo":[{"file_id":format!("{file}-small")},{"file_id":file}]})
}
/// Open the prompt of `field` and answer it; the effects of the answer.
async fn edit(e: &Engine, field: &str, sent: Value) -> Result<Vec<Effect>> {
    e.handle(&press(&format!("f:{CHAT}:welcome:{field}")), AT)
        .await?;
    e.handle(&send(sent), AT).await
}
async fn stored(e: &Engine) -> Result<Content> {
    let welcome: Welcome = e.db.settings(&e.scope(CHAT), "welcome").await?;
    Ok(welcome.content)
}
fn keys(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|row| row.as_array().into_iter().flatten())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
fn text_of(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn text_and_media_are_sent_apart_and_neither_replaces_the_other() -> Result<()> {
    let e = setup().await?;
    // The page keeps a key for each, and no key replaces both at once.
    let page = e.handle(&press(&format!("m:{CHAT}:welcome")), AT).await?;
    let on_page = keys(&page);
    assert!(on_page.contains(&format!("f:{CHAT}:welcome:text")));
    assert!(on_page.contains(&format!("f:{CHAT}:welcome:media")));
    assert!(!on_page.iter().any(|k| k.ends_with(":welcome:content")));

    // What the owner did: the text first, then the picture. The text stays.
    edit(&e, "text", json!({"text":"欢迎加入本群"})).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.text, "欢迎加入本群");
    assert!(saved.file_id.is_none());
    let page = edit(&e, "media", photo("pic-1")).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.text, "欢迎加入本群", "the picture kept the text");
    assert_eq!(saved.media_kind.as_deref(), Some("photo"));
    assert_eq!(saved.file_id.as_deref(), Some("pic-1"));
    // The page says both are set.
    let shown = text_of(&page);
    assert!(
        shown.contains("媒体: ✅") && shown.contains("文字: ✅"),
        "{shown}"
    );

    // Each is changed on its own afterwards.
    edit(&e, "text", json!({"text":"新的欢迎词"})).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.text, "新的欢迎词");
    assert_eq!(
        saved.file_id.as_deref(),
        Some("pic-1"),
        "the text kept the picture"
    );
    edit(&e, "media", photo("pic-2")).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.file_id.as_deref(), Some("pic-2"));
    assert_eq!(saved.text, "新的欢迎词");

    // The other way round: the picture first, then the text.
    e.db.put_settings(&e.scope(CHAT), "welcome", &Welcome::default())
        .await?;
    edit(&e, "media", photo("pic-3")).await?;
    edit(&e, "text", json!({"text":"后来才写的文字"})).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.file_id.as_deref(), Some("pic-3"));
    assert_eq!(saved.text, "后来才写的文字");
    Ok(())
}

#[tokio::test]
async fn formatting_buttons_and_the_kind_of_media_are_kept() -> Result<()> {
    let e = setup().await?;
    edit(&e, "buttons", json!({"text":"频道 - https://t.me/example"})).await?;
    edit(
        &e,
        "text",
        json!({"text":"粗体欢迎","entities":[{"type":"bold","offset":0,"length":2}]}),
    )
    .await?;
    edit(
        &e,
        "media",
        json!({"animation":{"file_id":"gif-1","mime_type":"video/mp4"},
            "document":{"file_id":"gif-1","mime_type":"video/mp4"}}),
    )
    .await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.media_kind.as_deref(), Some("animation"));
    assert_eq!(saved.animation_mime, "video/mp4");
    assert_eq!(
        saved.entities[0]["type"], "bold",
        "the media kept the formatting"
    );
    assert_eq!(saved.buttons[0][0]["text"], "频道", "and the buttons");
    // New text takes its own formatting; the buttons and the media stay.
    edit(&e, "text", json!({"text":"普通文字"})).await?;
    let saved = stored(&e).await?;
    assert!(saved.entities.is_empty());
    assert_eq!(saved.buttons[0][0]["url"], "https://t.me/example");
    assert_eq!(saved.file_id.as_deref(), Some("gif-1"));
    Ok(())
}

#[tokio::test]
async fn each_part_is_cleared_on_its_own_and_a_caption_becomes_the_text() -> Result<()> {
    let e = setup().await?;
    edit(&e, "text", json!({"text":"文字"})).await?;
    edit(&e, "media", photo("pic")).await?;
    // 「-」 at the media's prompt removes the media alone.
    edit(&e, "media", json!({"text":"-"})).await?;
    let saved = stored(&e).await?;
    assert!(saved.file_id.is_none() && saved.media_kind.is_none());
    assert_eq!(saved.text, "文字");
    // 「-」 at the text's prompt clears the text alone.
    edit(&e, "media", photo("pic")).await?;
    edit(&e, "text", json!({"text":"-"})).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.text, "");
    assert_eq!(saved.file_id.as_deref(), Some("pic"));
    // A picture sent with a caption brings its text along (as a scheduled
    // post's 修改媒體 does); one without leaves the text.
    let mut captioned = photo("pic-captioned");
    captioned["caption"] = json!("图片附的文字");
    captioned["caption_entities"] = json!([{"type":"italic","offset":0,"length":2}]);
    edit(&e, "media", captioned).await?;
    let saved = stored(&e).await?;
    assert_eq!(saved.text, "图片附的文字");
    assert_eq!(saved.entities[0]["type"], "italic");
    assert_eq!(saved.file_id.as_deref(), Some("pic-captioned"));
    Ok(())
}

#[tokio::test]
async fn the_wrong_kind_of_message_is_refused_and_nothing_changes() -> Result<()> {
    let e = setup().await?;
    edit(&e, "text", json!({"text":"原来的文字"})).await?;
    edit(&e, "media", photo("pic")).await?;
    let before = serde_json::to_value(stored(&e).await?)?;
    // A picture at the text's prompt, text at the media's.
    let mut captioned = photo("other");
    captioned["caption"] = json!("想一起换");
    assert!(edit(&e, "text", captioned).await.is_err());
    assert!(edit(&e, "media", json!({"text":"只有文字"})).await.is_err());
    // Text too long for a caption while a picture is set.
    assert!(
        edit(&e, "text", json!({"text":"字".repeat(1025)}))
            .await
            .is_err()
    );
    assert_eq!(serde_json::to_value(stored(&e).await?)?, before);
    // Exactly at the caption's length it is taken.
    edit(&e, "text", json!({"text":"字".repeat(1024)})).await?;
    assert_eq!(stored(&e).await?.text.chars().count(), 1024);
    // Without a picture a long text is fine; the picture is then refused
    // until the text is shortened.
    edit(&e, "media", json!({"text":"-"})).await?;
    edit(&e, "text", json!({"text":"字".repeat(2000)})).await?;
    let error = edit(&e, "media", photo("pic")).await.unwrap_err();
    assert_eq!(
        gouer::bot::editor::error_text(&error, "zh-CN").unwrap(),
        "配图片或视频时，欢迎文字最多 1024 字：请先把文字改短。"
    );
    assert!(stored(&e).await?.file_id.is_none());
    // The welcome on: its last part cannot be cleared.
    edit(&e, "text", json!({"text":"短文字"})).await?;
    settings::set_field(
        &e.db,
        &e.scope(CHAT),
        "welcome",
        "enabled",
        send(json!({"text":"true"})).message.as_ref().unwrap(),
    )
    .await?;
    assert!(edit(&e, "text", json!({"text":"-"})).await.is_err());
    assert_eq!(stored(&e).await?.text, "短文字");
    Ok(())
}

#[tokio::test]
async fn the_prompts_say_what_each_key_changes_and_list_the_variables() -> Result<()> {
    let e = setup().await?;
    edit(&e, "text", json!({"text":"欢迎 <b> 加入"})).await?;
    for (language, text_says, media_says) in [
        ("zh-TW", "只換文字", "只換媒體"),
        ("zh-CN", "只换文字", "只换媒体"),
        ("en", "only the text changes", "only the media changes"),
    ] {
        e.db.set_preferences(&e.tenant, ADMIN, language, "Asia/Shanghai")
            .await?;
        let prompt = text_of(
            &e.handle(&press(&format!("f:{CHAT}:welcome:text")), AT)
                .await?,
        );
        assert!(prompt.contains(text_says), "{language}: {prompt}");
        for variable in ["{AT}", "{MENTION}", "{NAME}", "{GROUPNAME}"] {
            assert!(prompt.contains(variable), "{language}: {variable}");
        }
        // What is set now is shown, escaped for the HTML menu.
        assert!(
            prompt.contains("欢迎 &lt;b&gt; 加入"),
            "{language}: {prompt}"
        );
        let prompt = text_of(
            &e.handle(&press(&format!("f:{CHAT}:welcome:media")), AT)
                .await?,
        );
        assert!(prompt.contains(media_says), "{language}: {prompt}");
    }
    Ok(())
}

fn newcomer(username: &str) -> User {
    User {
        id: 42,
        first_name: "小".into(),
        last_name: "魚".into(),
        username: username.into(),
        ..Default::default()
    }
}
fn welcome_of(text: &str) -> Welcome {
    Welcome {
        enabled: true,
        content: Content {
            text: text.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn the_welcome_opens_with_the_newcomers_at() -> Result<()> {
    // On unless a group turns it off, a welcome saved before 10-03 too.
    assert!(Welcome::default().mention);
    let saved: Welcome = serde_json::from_value(json!({"enabled":true,"content":{"text":"hi"}}))?;
    assert!(saved.mention);

    // An account with a username: 「@username」, linked to the member so it
    // notifies wherever it stands.
    let sent = welcome_of("欢迎加入本群").render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.method, "sendMessage");
    assert_eq!(sent.body["text"], "@xiaoyu 欢迎加入本群");
    let mention = &sent.body["entities"][0];
    assert_eq!(mention["type"], "text_mention");
    assert_eq!(
        (mention["offset"].as_i64(), mention["length"].as_i64()),
        (Some(0), Some(7))
    );
    assert_eq!(mention["user"]["id"], 42);
    // No username: the name, linked the same way.
    let sent = welcome_of("欢迎加入本群").render(CHAT, Some(&newcomer("")), "兔測")?;
    assert_eq!(sent.body["text"], "小 魚 欢迎加入本群");
    assert_eq!(sent.body["entities"][0]["type"], "text_mention");
    assert_eq!(sent.body["entities"][0]["length"], 3);
    // Switched off: as written.
    let off = Welcome {
        mention: false,
        ..welcome_of("欢迎加入本群")
    };
    let sent = off.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["text"], "欢迎加入本群");
    assert!(sent.body.get("entities").is_none());
    Ok(())
}

#[test]
fn a_text_that_places_the_newcomer_is_left_as_written() -> Result<()> {
    for (text, expected) in [
        ("欢迎 {AT} 加入 {GROUPNAME}", "欢迎 @xiaoyu 加入 兔測"),
        ("欢迎 {MENTION} 加入", "欢迎 小 魚 加入"),
        ("欢迎 @{USERNAME}", "欢迎 @xiaoyu"),
    ] {
        let sent = welcome_of(text).render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
        assert_eq!(sent.body["text"], expected, "{text}");
    }
    // {AT} between other words still links the member (a bare @username
    // touching Chinese characters would not be read as a mention).
    let sent = welcome_of("欢迎{AT}加入").render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["text"], "欢迎@xiaoyu加入");
    let mention = &sent.body["entities"][0];
    assert_eq!(mention["type"], "text_mention");
    assert_eq!(
        (mention["offset"].as_i64(), mention["length"].as_i64()),
        (Some(2), Some(7))
    );
    // A plain name is not a mention: the @ is still put in front.
    let sent = welcome_of("欢迎 {NAME}").render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["text"], "@xiaoyu 欢迎 小 魚");
    Ok(())
}

#[test]
fn the_at_goes_with_media_formatting_and_html() -> Result<()> {
    // A picture: the caption opens with it; a picture alone is captioned
    // with it; a sticker shows no caption and goes as it is.
    let mut welcome = welcome_of("看图");
    welcome.content.media_kind = Some("photo".into());
    welcome.content.file_id = Some("pic".into());
    let sent = welcome.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.method, "sendPhoto");
    assert_eq!(sent.body["caption"], "@xiaoyu 看图");
    assert_eq!(sent.body["caption_entities"][0]["type"], "text_mention");
    welcome.content.text.clear();
    let sent = welcome.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["caption"], "@xiaoyu");
    welcome.content.media_kind = Some("sticker".into());
    let sent = welcome.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.method, "sendSticker");
    assert!(sent.body.get("caption").is_none());

    // The text's own formatting moves along with the text.
    let mut welcome = welcome_of("粗体 欢迎");
    welcome.content.entities = vec![json!({"type":"bold","offset":0,"length":2})];
    let sent = welcome.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["text"], "@xiaoyu 粗体 欢迎");
    let bold = sent.body["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "bold")
        .unwrap();
    assert_eq!(
        (bold["offset"].as_i64(), bold["length"].as_i64()),
        (Some(8), Some(2))
    );

    // A welcome carried over as HTML: a link in place of the entity, and a
    // name's own characters escaped.
    let mut welcome = welcome_of("<b>欢迎</b>");
    welcome.content.html = true;
    let sent = welcome.render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(
        sent.body["text"],
        "<a href=\"tg://user?id=42\">@xiaoyu</a> <b>欢迎</b>"
    );
    assert_eq!(sent.body["parse_mode"], "HTML");
    let mut plain = newcomer("");
    plain.first_name = "<A&B>".into();
    plain.last_name.clear();
    let sent = welcome.render(CHAT, Some(&plain), "兔測")?;
    assert_eq!(
        sent.body["text"],
        "<a href=\"tg://user?id=42\">&lt;A&amp;B&gt;</a> <b>欢迎</b>"
    );
    Ok(())
}

#[test]
fn a_welcome_with_no_room_left_goes_as_written_and_an_unset_one_is_refused() -> Result<()> {
    // At the platform's length there is no room for the name: the welcome
    // still goes, as written.
    let full = "字".repeat(4096);
    let sent = welcome_of(&full).render(CHAT, Some(&newcomer("xiaoyu")), "兔測")?;
    assert_eq!(sent.body["text"].as_str().unwrap().chars().count(), 4096);
    assert!(sent.body.get("entities").is_none());
    // Nothing set is refused as before, not sent as a bare @.
    assert!(
        Welcome::default()
            .render(CHAT, Some(&newcomer("xiaoyu")), "兔測")
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn the_switch_is_on_the_page_and_a_joining_member_is_greeted_with_it() -> Result<()> {
    let e = setup().await?;
    let page = e.handle(&press(&format!("m:{CHAT}:welcome")), AT).await?;
    assert!(
        text_of(&page).contains("@ 新成员: ✅"),
        "{}",
        text_of(&page)
    );
    assert!(keys(&page).contains(&format!("f:{CHAT}:welcome:mention")));
    edit(&e, "text", json!({"text":"欢迎加入"})).await?;
    settings::set_field(
        &e.db,
        &e.scope(CHAT),
        "welcome",
        "enabled",
        send(json!({"text":"true"})).message.as_ref().unwrap(),
    )
    .await?;

    // The preview shows the administrator what a newcomer gets.
    let preview = e
        .handle(&press(&format!("preview:{CHAT}:welcome")), AT)
        .await?;
    assert!(text_of(&preview).contains("Admin 欢迎加入"), "{preview:?}");

    // A member joins: the queued welcome opens with their @.
    let greeted = |at: i64| {
        let e = &e;
        async move {
            let visit = welcome::observe(
                &e.db,
                &e.scope(CHAT),
                &newcomer("xiaoyu"),
                "兔測",
                at,
                at,
                false,
            )
            .await?
            .expect("a visit");
            welcome::ready(&e.db, &e.scope(CHAT), 42, &visit.cycle, at).await?;
            let body: String = sqlx::query_scalar(&e.db.sql(
                "SELECT body FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY due_at DESC LIMIT 1",
            ))
            .bind(&e.tenant)
            .bind(format!("%:welcome:{CHAT}:{}", visit.cycle))
            .fetch_one(&e.db.pool)
            .await?;
            let effect: Effect = serde_json::from_str(&body)?;
            welcome::leave(&e.db, &e.scope(CHAT), 42, at + 1, at + 1).await?;
            anyhow::Ok(effect.body["text"].as_str().unwrap_or_default().to_owned())
        }
    };
    assert_eq!(greeted(AT + 10).await?, "@xiaoyu 欢迎加入");

    // The page's key turns it off for this group; the next welcome is plain.
    e.handle(&press(&format!("f:{CHAT}:welcome:mention")), AT)
        .await?;
    let welcome: Welcome = e.db.settings(&e.scope(CHAT), "welcome").await?;
    assert!(!welcome.mention);
    assert_eq!(greeted(AT + 20).await?, "欢迎加入");
    Ok(())
}
