//! Media and link cleanup (A1): per-kind timed deletion that applies to
//! administrators too, one owner-managed whitelist, and immediate link blocking.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    db::Database,
    model::Update,
    moderation::rules::{CleanupSettings, LinkBlockSettings},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
const MEMBER: i64 = 42;
/// An administrator the bot's owners gave nothing, and a whitelisted member.
const STRAY: i64 = 8;
const LISTED: i64 = 44;

#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<(String, Value)>>,
    file: Mutex<Option<Vec<u8>>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => self.members.lock().unwrap().get(&body["user_id"].as_i64().unwrap()).cloned().unwrap_or_else(|| {
                match body["user_id"].as_i64() {
                    Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                    Some(ADMIN) | Some(99) => json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}),
                    _ => json!({"status":"member"}),
                }
            }),
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群"}),
            "sendMessage" | "editMessageText" => json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}}),
            _ => json!(true),
        })
    }
    async fn download(&self, _: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        self.file
            .lock()
            .unwrap()
            .clone()
            .ok_or(ApiError::InvalidResponse)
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let e = Engine {
        db,
        api: api.clone(),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    // The administrator ADMIN manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, 0).await?;
    // Let ordinary administrators manage settings so owner-only fields are the
    // only thing standing between them and the whitelist.
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    Ok((e, api))
}
fn group_message(id: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"U"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn private_message(id: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"U"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn callback(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"U"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// Pending deletion jobs: (message id, due time).
async fn deletions(e: &Engine) -> Result<Vec<(i64, i64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(&e.db.sql(
        "SELECT body, due_at FROM jobs WHERE tenant=? AND kind='telegram' AND state='pending' ORDER BY due_at, id",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let mut found: Vec<(i64, i64)> = rows
        .into_iter()
        .filter_map(|(body, due)| {
            let v: Value = serde_json::from_str(&body).ok()?;
            (v["method"] == "deleteMessages")
                .then(|| (v["body"]["message_ids"][0].as_i64().unwrap(), due))
        })
        .collect();
    found.sort_unstable();
    Ok(found)
}
async fn whitelist(e: &Engine) -> Result<Vec<i64>> {
    let s: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    Ok(s.whitelist)
}

#[tokio::test]
async fn each_kind_is_deleted_after_the_delay_and_administrators_are_passed_by() -> Result<()> {
    // 10-10 (the user: 「管理員…理論上就是該豁免一切預設限制」): the cleanup
    // passes administrators by, as every member rule does; it removed
    // theirs too before.
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            stickers: true,
            links: true,
            emoji: true,
            hidden_links: true,
            after: 15,
            ..Default::default()
        },
    )
    .await?;
    let cases = [
        (1, MEMBER, json!({"photo":[{"file_id":"p"}]})),
        (2, ADMIN, json!({"photo":[{"file_id":"p"}]})),
        (3, OWNER, json!({"sticker":{"file_id":"s"}})),
        (4, MEMBER, json!({"text":"看 https://example.test"})),
        (
            5,
            ADMIN,
            json!({"text":"點這裡","entities":[{"type":"text_link","offset":0,"length":3,"url":"https://x.y"}]}),
        ),
        (6, MEMBER, json!({"text":"太棒了 😀"})),
        (
            7,
            MEMBER,
            json!({"text":"x","entities":[{"type":"custom_emoji","offset":0,"length":1,"custom_emoji_id":"1"}]}),
        ),
    ];
    for (id, from, extra) in cases {
        e.handle(&group_message(id, from, extra), AT).await?;
    }
    // 「屏蔽媒體」 covers videos (MP4) and GIFs too.
    e.handle(
        &group_message(8, MEMBER, json!({"video":{"file_id":"v"}})),
        AT,
    )
    .await?;
    e.handle(
        &group_message(
            9,
            MEMBER,
            json!({"animation":{"file_id":"g"},"document":{"file_id":"g"}}),
        ),
        AT,
    )
    .await?;
    // Plain text, a document and a voice message are left alone.
    e.handle(&group_message(10, MEMBER, json!({"text":"hello"})), AT)
        .await?;
    e.handle(
        &group_message(11, MEMBER, json!({"document":{"file_id":"d"}})),
        AT,
    )
    .await?;
    e.handle(
        &group_message(12, MEMBER, json!({"voice":{"file_id":"o"}})),
        AT,
    )
    .await?;
    // The members' go; the administrator's photo and link (2, 5) and the
    // owner's sticker (3) stay.
    let due: Vec<(i64, i64)> = deletions(&e).await?;
    assert_eq!(
        due,
        [1, 4, 6, 7, 8, 9].map(|m| (m, AT + 15)).to_vec(),
        "{due:?}"
    );
    Ok(())
}

#[tokio::test]
async fn whitelisted_members_are_exempt_and_switches_are_independent() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            links: false,
            after: 0,
            whitelist: vec![ADMIN],
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(1, ADMIN, json!({"photo":[{"file_id":"p"}]})),
        AT,
    )
    .await?;
    e.handle(&group_message(2, MEMBER, json!({"text":"https://a.b"})), AT)
        .await?;
    e.handle(
        &group_message(3, MEMBER, json!({"photo":[{"file_id":"p"}]})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(3, AT)]);
    Ok(())
}

#[tokio::test]
async fn link_blocking_deletes_every_link_at_once_and_shares_the_whitelist() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            after: 60,
            whitelist: vec![MEMBER],
            ..Default::default()
        },
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(1, ADMIN, json!({"text":"see www.example.test"})),
        AT,
    )
    .await?;
    e.handle(&group_message(2, OWNER, json!({"text":"hi","entities":[{"type":"text_link","offset":0,"length":2,"url":"https://x"}]})), AT)
        .await?;
    e.handle(&group_message(3, MEMBER, json!({"text":"https://x"})), AT)
        .await?;
    e.handle(&group_message(4, ADMIN, json!({"text":"no link here"})), AT)
        .await?;
    // Administrators are passed by (10-10), and so is the whitelisted
    // member; another member's link goes at once.
    assert!(deletions(&e).await?.is_empty());
    e.handle(&group_message(5, 43, json!({"text":"https://x"})), AT)
        .await?;
    assert_eq!(deletions(&e).await?, vec![(5, AT)]);
    Ok(())
}

#[tokio::test]
async fn whoever_operates_the_bot_edits_the_whitelist_and_switches_need_delete_rights() -> Result<()>
{
    let (e, api) = setup().await?;
    // The administrator on 授權名單 may toggle a switch (both have delete
    // rights)…
    e.handle(&callback(1, ADMIN, &format!("f:{CHAT}:cleanup:photos")), AT)
        .await?;
    let s: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert!(s.photos);
    // …and edit the whitelist (10-10: whoever operates the bot; the group's
    // creator alone before).
    e.handle(
        &callback(2, ADMIN, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    e.handle(&private_message(3, ADMIN, json!({"text":"41"})), AT)
        .await?;
    assert_eq!(whitelist(&e).await?, vec![41]);
    // An administrator the owners gave nothing opens no field of it.
    api.members.lock().unwrap().insert(
        STRAY,
        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}),
    );
    assert!(
        e.handle(
            &callback(30, STRAY, &format!("f:{CHAT}:cleanup:whitelist")),
            AT
        )
        .await
        .is_err()
    );
    assert_eq!(whitelist(&e).await?, vec![41]);
    e.handle(
        &callback(4, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    e.handle(&private_message(5, OWNER, json!({"text":"42\n43"})), AT)
        .await?;
    assert_eq!(whitelist(&e).await?, vec![42, 43]);
    // A switch cannot be enabled without delete rights for the bot.
    api.members.lock().unwrap().insert(
        99,
        json!({"status":"administrator","can_delete_messages":false}),
    );
    assert!(
        e.handle(
            &callback(6, OWNER, &format!("f:{CHAT}:linkblock:enabled")),
            AT
        )
        .await
        .is_err()
    );
    let block: LinkBlockSettings = e.db.settings(&e.scope(CHAT), "linkblock").await?;
    assert!(!block.enabled);
    // Words must stay distinct and non-empty.
    e.handle(
        &callback(7, OWNER, &format!("f:{CHAT}:cleanup:unwhitelist_word")),
        AT,
    )
    .await?;
    assert!(
        e.handle(&private_message(8, OWNER, json!({"text":"加白"})), AT)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn reply_keywords_add_and_remove_members_from_the_whitelist() -> Result<()> {
    let (e, api) = setup().await?;
    api.members.lock().unwrap().insert(
        STRAY,
        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}),
    );
    let reply = |id: i64, from: i64, text: &str| {
        group_message(
            id,
            from,
            json!({"text":text,"reply_to_message":{"message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"M"},"text":"hi"}}),
        )
    };
    // An administrator the owners gave nothing is told so and nothing
    // changes.
    let effects = e.handle(&reply(1, STRAY, "加白"), AT).await?;
    assert_eq!(effects.len(), 1);
    assert!(
        effects[0].body["text"]
            .as_str()
            .unwrap()
            .contains("你沒有業主的授權")
    );
    assert!(whitelist(&e).await?.is_empty());
    // Someone on 授權名單 adds and removes (10-10), as the owner does.
    e.handle(&reply(10, ADMIN, "加白"), AT).await?;
    assert_eq!(whitelist(&e).await?, vec![MEMBER]);
    e.handle(&reply(11, ADMIN, "移白"), AT).await?;
    assert!(whitelist(&e).await?.is_empty());
    // A member typing the word is just chatting.
    assert!(e.handle(&reply(2, MEMBER, "加白"), AT).await?.is_empty());
    let effects = e.handle(&reply(3, OWNER, "加白"), AT).await?;
    assert!(effects[0].body["text"].as_str().unwrap().contains("42"));
    assert_eq!(whitelist(&e).await?, vec![MEMBER]);
    e.handle(&reply(4, OWNER, "加白"), AT).await?;
    assert_eq!(whitelist(&e).await?, vec![MEMBER]);
    e.handle(&reply(5, OWNER, "移白"), AT).await?;
    assert!(whitelist(&e).await?.is_empty());
    // The whitelisted member's photo is skipped while listed.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            after: 0,
            whitelist: vec![MEMBER],
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(6, MEMBER, json!({"photo":[{"file_id":"p"}]})),
        AT,
    )
    .await?;
    assert!(deletions(&e).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn csv_attachment_replaces_the_whitelist() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(
        &callback(1, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_some()
    );
    *api.file.lock().unwrap() = Some(b"42, 43;abc\n44\n".to_vec());
    e.handle(
        &private_message(
            2,
            OWNER,
            json!({"document":{"file_id":"csv","file_name":"list.csv"}}),
        ),
        AT,
    )
    .await?;
    assert_eq!(whitelist(&e).await?, vec![42, 43, 44]);
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_none()
    );
    // Members only: a channel's id (-100…), any other negative number and
    // Telegram's shared accounts are skipped like any other stray text
    // (09-28).
    e.handle(
        &callback(10, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    *api.file.lock().unwrap() =
        Some(b"42,-1001234567890;-5\n-123456789,0,43\n777000 1087968824;136817688\n".to_vec());
    e.handle(
        &private_message(
            11,
            OWNER,
            json!({"document":{"file_id":"csv","file_name":"list.csv"}}),
        ),
        AT,
    )
    .await?;
    assert_eq!(whitelist(&e).await?, vec![42, 43]);
    // An unreadable or empty file changes nothing and keeps the prompt open.
    e.handle(
        &callback(3, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    *api.file.lock().unwrap() = Some(b"no ids here".to_vec());
    assert!(
        e.handle(
            &private_message(
                4,
                OWNER,
                json!({"document":{"file_id":"csv","file_name":"x.csv"}})
            ),
            AT,
        )
        .await
        .is_err()
    );
    assert_eq!(whitelist(&e).await?, vec![42, 43]);
    // A shared account already listed stays, as on the page: an old 777000
    // (still exempting the linked channel's automatic forwards) is kept when
    // the file lists it; a newly listed one is skipped.
    let listed: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![777_000, 42],
            ..listed
        },
    )
    .await?;
    e.handle(
        &callback(20, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    *api.file.lock().unwrap() = Some(b"777000,42,43\n1087968824;136817688\n".to_vec());
    e.handle(
        &private_message(
            21,
            OWNER,
            json!({"document":{"file_id":"csv","file_name":"list.csv"}}),
        ),
        AT,
    )
    .await?;
    assert_eq!(whitelist(&e).await?, vec![777_000, 42, 43]);
    // Left out of the file, it goes like any other entry.
    e.handle(
        &callback(22, OWNER, &format!("f:{CHAT}:cleanup:whitelist")),
        AT,
    )
    .await?;
    *api.file.lock().unwrap() = Some(b"42,43,777000x".to_vec());
    e.handle(
        &private_message(
            23,
            OWNER,
            json!({"document":{"file_id":"csv","file_name":"list.csv"}}),
        ),
        AT,
    )
    .await?;
    assert_eq!(whitelist(&e).await?, vec![42, 43]);
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R53, R54, R56, R57, R60, F321, F552) ----------

/// The page a click or input lands on, as text with its buttons.
fn page_of(effects: &[gouer::model::Effect]) -> String {
    effects
        .iter()
        .rev()
        .find(|x| x.body.get("reply_markup").is_some())
        .map(|x| format!("{}\n{}", x.body["text"], x.body["reply_markup"]))
        .unwrap_or_default()
}
/// The owner reads the pages in `language` (the preference needs the
/// owner's row first).
async fn owner_reads(e: &Engine, language: &str) -> Result<()> {
    e.db.save_user(
        &e.tenant,
        &serde_json::from_value(json!({"id":OWNER,"first_name":"O"}))?,
    )
    .await?;
    e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Taipei")
        .await?;
    Ok(())
}
fn edited_message(id: i64, from: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"edit_date":AT+5,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"U"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"edited_message":message})).unwrap()
}

#[tokio::test]
async fn the_master_switch_rests_every_item_and_keeps_their_settings() -> Result<()> {
    let (e, _) = setup().await?;
    // Saved before 09-29 (no switch): on, so nothing changes on upgrade.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &json!({"photos":true,"stickers":true,"links":true,"emoji":true,"after":0}),
    )
    .await?;
    let stored: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert!(stored.enabled && CleanupSettings::default().enabled);
    e.handle(
        &group_message(1, MEMBER, json!({"photo":[{"file_id":"p"}]})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(1, AT)]);
    // The anti-spam page shows the switch; off, every item rests…
    let page = e
        .handle(&callback(2, OWNER, &format!("m:{CHAT}:spam")), AT)
        .await?;
    let shown = page_of(&page);
    assert!(
        shown.contains("媒體清理總開關: ✅ 開啟")
            && shown.contains(&format!("s:{CHAT}:cleanup:enabled:false:@spam")),
        "{shown}"
    );
    e.handle(
        &callback(3, OWNER, &format!("s:{CHAT}:cleanup:enabled:false:@spam")),
        AT,
    )
    .await?;
    let stored: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert!(!stored.enabled);
    for (id, extra) in [
        (4, json!({"photo":[{"file_id":"p"}]})),
        (5, json!({"sticker":{"file_id":"s"}})),
        (6, json!({"text":"https://a.test"})),
        (7, json!({"text":"😀"})),
    ] {
        e.handle(&group_message(id, MEMBER, extra), AT).await?;
    }
    assert_eq!(deletions(&e).await?, vec![(1, AT)]);
    // …keeping their ticks, back at once when it is on again.
    assert!(stored.photos && stored.stickers && stored.links && stored.emoji);
    e.handle(
        &callback(8, OWNER, &format!("s:{CHAT}:cleanup:enabled:true:@spam")),
        AT,
    )
    .await?;
    e.handle(
        &group_message(9, MEMBER, json!({"sticker":{"file_id":"s"}})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(1, AT), (9, AT)]);
    Ok(())
}

#[tokio::test]
async fn photos_and_videos_sent_as_files_count_as_media() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            after: 0,
            ..Default::default()
        },
    )
    .await?;
    let file = |mime: &str| json!({"document":{"file_id":"d","mime_type":mime,"file_name":"x"}});
    e.handle(&group_message(1, MEMBER, file("image/jpeg")), AT)
        .await?;
    e.handle(&group_message(2, MEMBER, file("video/mp4")), AT)
        .await?;
    e.handle(&group_message(3, MEMBER, file("VIDEO/QuickTime")), AT)
        .await?;
    // Any other file is not media.
    e.handle(&group_message(4, MEMBER, file("application/pdf")), AT)
        .await?;
    e.handle(
        &group_message(5, MEMBER, json!({"document":{"file_id":"d"}})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(1, AT), (2, AT), (3, AT)]);
    Ok(())
}

#[test]
fn emoji_ranges_cover_the_blocks_left_out_before() {
    use gouer::moderation::rules::emoji_in;
    // Shown as pictures on their own (⭐ ⌛ ⏰ …), or with the emoji
    // selector U+FE0F as keyboards send them (⬆️ ▶️ ©️ …), keycaps, and the
    // blocks counted before.
    for text in [
        "⭐",
        "⌛",
        "⌚",
        "⏰",
        "⏳",
        "⏩",
        "◽",
        "◾",
        "⬛",
        "⬜",
        "⭕",
        "⬆\u{FE0F}",
        "⬅\u{FE0F}",
        "▶\u{FE0F}",
        "◀\u{FE0F}",
        "©\u{FE0F}",
        "®\u{FE0F}",
        "‼\u{FE0F}",
        "⁉\u{FE0F}",
        "™\u{FE0F}",
        "ℹ\u{FE0F}",
        "↔\u{FE0F}",
        "↩\u{FE0F}",
        "⌨\u{FE0F}",
        "⏏\u{FE0F}",
        "⏱\u{FE0F}",
        "⏸\u{FE0F}",
        "Ⓜ\u{FE0F}",
        "▪\u{FE0F}",
        "◻\u{FE0F}",
        "⤴\u{FE0F}",
        "〰\u{FE0F}",
        "〽\u{FE0F}",
        "㊗\u{FE0F}",
        "㊙\u{FE0F}",
        "1\u{FE0F}\u{20E3}",
        "#\u{FE0F}\u{20E3}",
        "看 😀",
        "🀄",
        "☀",
        "✅",
        "🇨🇳",
        "🫠",
    ] {
        assert!(emoji_in(text), "{text:?}");
    }
    // Text, arrows and signs without the selector are not emoji.
    for text in [
        "hello",
        "中文。",
        "→ ←",
        "↔",
        "©",
        "™ 2026",
        "1. 2. 3.",
        "#1",
        "▶ play",
        "⬆",
        "",
    ] {
        assert!(!emoji_in(text), "{text:?}");
    }
}

#[tokio::test]
async fn dice_and_newly_covered_emoji_are_cleared() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            emoji: true,
            after: 0,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(1, MEMBER, json!({"dice":{"emoji":"🎲","value":3}})),
        AT,
    )
    .await?;
    e.handle(&group_message(2, MEMBER, json!({"text":"好 ⭐"})), AT)
        .await?;
    e.handle(
        &group_message(3, MEMBER, json!({"text":"上 ⬆\u{FE0F}"})),
        AT,
    )
    .await?;
    e.handle(&group_message(4, MEMBER, json!({"text":"上 →"})), AT)
        .await?;
    assert_eq!(deletions(&e).await?, vec![(1, AT), (2, AT), (3, AT)]);
    Ok(())
}

#[tokio::test]
async fn the_cleanup_delay_is_typed_to_the_second() -> Result<()> {
    let (e, _) = setup().await?;
    owner_reads(&e, "zh-CN").await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            ..Default::default()
        },
    )
    .await?;
    let more = e
        .handle(&callback(1, OWNER, &format!("m:{CHAT}:spam:more")), AT)
        .await?;
    let shown = page_of(&more);
    assert!(
        shown.contains("清理延迟: 15 秒")
            && shown.contains(&format!("f:{CHAT}:cleanup:after:@spam/more")),
        "{shown}"
    );
    let prompt = e
        .handle(
            &callback(2, OWNER, &format!("f:{CHAT}:cleanup:after:@spam/more")),
            AT,
        )
        .await?;
    assert!(page_of(&prompt).contains("精确到秒"), "{prompt:?}");
    let page = e
        .handle(&private_message(3, OWNER, json!({"text":"1分30秒"})), AT)
        .await?;
    let stored: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert_eq!(stored.after, 90);
    assert!(page_of(&page).contains("清理延迟: 1 分 30 秒"), "{page:?}");
    e.handle(
        &group_message(4, MEMBER, json!({"photo":[{"file_id":"p"}]})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(4, AT + 90)]);
    Ok(())
}

#[tokio::test]
async fn timed_media_deletion_spares_the_whitelist_and_goes_to_the_second() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "delete",
        &json!({"media_after":45,"media_kinds":["video"]}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![LISTED],
            ..Default::default()
        },
    )
    .await?;
    let video = json!({"video":{"file_id":"v"}});
    // A whitelisted member's video stays; anyone else's goes 45 s later,
    // an administrator's, the owner's and an anonymous administrator's too
    // (10-16, the user: 「不分身份，管理員和群主的媒體也刪」).
    e.handle(&group_message(1, LISTED, video.clone()), AT)
        .await?;
    e.handle(&group_message(10, ADMIN, video.clone()), AT)
        .await?;
    e.handle(&group_message(2, MEMBER, video.clone()), AT)
        .await?;
    e.handle(&group_message(3, OWNER, video.clone()), AT)
        .await?;
    let mut anonymous = video.clone();
    anonymous["sender_chat"] = json!({"id":CHAT,"type":"supergroup","title":"測試群"});
    e.handle(&group_message(11, 1_087_968_824, anonymous), AT)
        .await?;
    // A video sent as a file is a video; one whose caption reads as a
    // command, or put in by an edit, goes too.
    e.handle(
        &group_message(
            4,
            MEMBER,
            json!({"document":{"file_id":"d","mime_type":"video/mp4"}}),
        ),
        AT,
    )
    .await?;
    e.handle(
        &group_message(
            5,
            MEMBER,
            json!({"video":{"file_id":"v"},"caption":"/start"}),
        ),
        AT,
    )
    .await?;
    e.handle(&edited_message(6, MEMBER, video.clone()), AT)
        .await?;
    assert_eq!(
        deletions(&e).await?,
        [2, 3, 4, 5, 6, 10, 11].map(|m| (m, AT + 45)).to_vec()
    );
    // With the cleanup's 屏蔽媒體 too, one deletion, whichever is first.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            after: 15,
            whitelist: vec![LISTED],
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group_message(7, MEMBER, video.clone()), AT)
        .await?;
    e.handle(&group_message(8, LISTED, video.clone()), AT)
        .await?;
    // The cleanup passes an administrator by; the timed deletion does not.
    e.handle(&group_message(9, ADMIN, video.clone()), AT)
        .await?;
    let due = deletions(&e).await?;
    assert_eq!(due.iter().filter(|(m, _)| *m == 7).count(), 1);
    assert!(due.contains(&(7, AT + 15)), "{due:?}");
    assert!(!due.iter().any(|(m, _)| *m == 8 || *m == 1));
    assert_eq!(
        due.iter().filter(|(m, _)| *m == 9).collect::<Vec<_>>(),
        [&(9, AT + 45)],
        "{due:?}"
    );
    // An administrator on the 白名單 keeps theirs; with the list's cleanup
    // switch off, a listed member's goes.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![LISTED, ADMIN],
            exempt_cleanup: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group_message(12, ADMIN, video.clone()), AT)
        .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![LISTED],
            exempt_cleanup: false,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group_message(13, LISTED, video), AT).await?;
    let due = deletions(&e).await?;
    assert!(!due.iter().any(|(m, _)| *m == 12), "{due:?}");
    assert!(due.contains(&(13, AT + 45)), "{due:?}");
    Ok(())
}

#[tokio::test]
async fn the_whitelist_page_says_what_it_exempts() -> Result<()> {
    let (e, _) = setup().await?;
    for (language, said, not_said) in [
        (
            "zh-CN",
            [
                "下面打勾的规则不罚他",
                "媒体定时删除",
                "链接封锁",
                "色情检测",
            ],
            "白名单用户不受反垃圾限制",
        ),
        (
            "zh-TW",
            [
                "下面打勾的規則不罰他",
                "媒體定時刪除",
                "連結封鎖",
                "色情檢測",
            ],
            "白名單用戶不受反垃圾限制",
        ),
        (
            "en",
            [
                "the rules ticked below pass them by",
                "timed media deletion",
                "link lockdown",
                "NSFW check",
            ],
            "exempt from anti-spam",
        ),
    ] {
        owner_reads(&e, language).await?;
        let page = e
            .handle(&callback(1, OWNER, &format!("m:{CHAT}:spam:wl")), AT)
            .await?;
        let shown = page_of(&page);
        for part in said {
            assert!(shown.contains(part), "{language}: {part} in {shown}");
        }
        assert!(!shown.contains(not_said), "{language}: {shown}");
    }
    Ok(())
}

/// 白名單 (第三組, 10-10: 「可以根據設定，豁免一些或全部的規矩規範」): no
/// right to operate, and the rules the group ticked pass its members by,
/// one switch a rule. The cleanup and the reaction limit start ticked, as
/// the list always passed them; nothing else does until the group says so.
#[tokio::test]
async fn the_whitelist_passes_its_members_by_the_rules_the_group_ticked() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let cleanup = |tick: fn(&mut CleanupSettings)| {
        let mut settings = CleanupSettings {
            links: true,
            after: 0,
            whitelist: vec![LISTED],
            ..Default::default()
        };
        tick(&mut settings);
        settings
    };
    let punished = |effects: &[gouer::model::Effect]| {
        effects
            .iter()
            .any(|x| matches!(x.method.as_str(), "restrictChatMember" | "banChatMember"))
    };
    e.db.put_settings(
        &scope,
        "words",
        &json!({"enabled":true,"words":["badword"],"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    // As it starts: their link stays, their banned word is punished.
    e.db.put_settings(&scope, "cleanup", &cleanup(|_| {}))
        .await?;
    e.handle(&group_message(1, LISTED, json!({"text":"https://x"})), AT)
        .await?;
    assert!(deletions(&e).await?.is_empty());
    let said = e
        .handle(&group_message(2, LISTED, json!({"text":"badword"})), AT)
        .await?;
    assert!(punished(&said), "{said:?}");
    // Ticked, the banned words pass them by; another member is punished.
    e.db.put_settings(&scope, "cleanup", &cleanup(|s| s.exempt_words = true))
        .await?;
    let said = e
        .handle(
            &group_message(3, LISTED, json!({"text":"badword"})),
            AT + 700,
        )
        .await?;
    assert!(!punished(&said) && said.is_empty(), "{said:?}");
    let said = e
        .handle(
            &group_message(4, MEMBER, json!({"text":"badword"})),
            AT + 700,
        )
        .await?;
    assert!(punished(&said), "{said:?}");
    // Unticked, the cleanup takes their link as anyone's.
    e.db.put_settings(&scope, "cleanup", &cleanup(|s| s.exempt_cleanup = false))
        .await?;
    e.handle(
        &group_message(5, LISTED, json!({"text":"https://x"})),
        AT + 1400,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(5, AT + 1400)]);
    // The flood and link rule of 反垃圾, and the group closed by hand.
    e.db.put_settings(&scope, "words", &json!({"enabled":false}))
        .await?;
    e.db.put_settings(
        &scope,
        "spam",
        &json!({"enabled":true,"links":true,"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    e.db.put_settings(&scope, "cleanup", &cleanup(|_| {}))
        .await?;
    let said = e
        .handle(
            &group_message(6, LISTED, json!({"text":"https://x"})),
            AT + 2100,
        )
        .await?;
    assert!(punished(&said), "{said:?}");
    e.db.put_settings(&scope, "cleanup", &cleanup(|s| s.exempt_spam = true))
        .await?;
    let said = e
        .handle(
            &group_message(7, LISTED, json!({"text":"https://x"})),
            AT + 2800,
        )
        .await?;
    assert!(!punished(&said), "{said:?}");
    e.db.put_settings(&scope, "spam", &json!({"enabled":false}))
        .await?;
    e.db.put_settings(
        &scope,
        "group_state",
        &json!({"closed":true,"manual_closed":true}),
    )
    .await?;
    let gone = e
        .handle(
            &group_message(8, LISTED, json!({"text":"hello"})),
            AT + 3500,
        )
        .await?;
    assert!(gone.iter().any(|x| x.method == "deleteMessage"), "{gone:?}");
    e.db.put_settings(&scope, "cleanup", &cleanup(|s| s.exempt_closed = true))
        .await?;
    let stays = e
        .handle(
            &group_message(9, LISTED, json!({"text":"hello"})),
            AT + 3500,
        )
        .await?;
    assert!(
        !stays.iter().any(|x| x.method == "deleteMessage"),
        "{stays:?}"
    );
    // The list gives nothing else: its members operate nothing.
    assert!(e.require_manage(CHAT, LISTED).await.is_err());
    // The page has one tick a rule; a click switches it.
    let page = e
        .handle(&callback(20, OWNER, &format!("m:{CHAT}:spam:wl")), AT)
        .await?;
    let shown = page_of(&page);
    for field in [
        "exempt_cleanup",
        "exempt_reactions",
        "exempt_closed",
        "exempt_words",
        "exempt_spam",
        "exempt_speak",
        "exempt_nsfw",
        "exempt_ai",
    ] {
        assert!(
            shown.contains(&format!("f:{CHAT}:cleanup:{field}")),
            "{field}: {shown}"
        );
    }
    e.handle(
        &callback(21, OWNER, &format!("f:{CHAT}:cleanup:exempt_ai:@spam/wl")),
        AT,
    )
    .await?;
    let now: CleanupSettings = e.db.settings(&scope, "cleanup").await?;
    assert!(now.exempt_ai && now.exempt_closed && !now.exempt_words);
    Ok(())
}

#[tokio::test]
async fn link_lockdown_catches_every_kind_of_link() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let cases = [
        // A web address as text, any letter case, and a bare domain the
        // platform marked or not.
        json!({"text":"看 https://a.test"}),
        json!({"text":"看 HTTPS://A.TEST/X"}),
        json!({"text":"加我 abc-shop.xyz 便宜"}),
        json!({"text":"example.com","entities":[{"type":"url","offset":0,"length":11}]}),
        json!({"text":"WWW.Example.org"}),
        // Telegram links under their names.
        json!({"text":"進群 t.me/somegroup"}),
        json!({"text":"telegram.me/somegroup"}),
        json!({"text":"tg://resolve?domain=somegroup"}),
        // Hidden behind text.
        json!({"text":"點這裡","entities":[{"type":"text_link","offset":0,"length":3,"url":"https://x.y"}]}),
        // A picture's or a video's caption.
        json!({"photo":[{"file_id":"p"}],"caption":"看 https://c.test"}),
        json!({"video":{"file_id":"v"},"caption":"點我","caption_entities":[{"type":"text_link","offset":0,"length":2,"url":"https://x.y"}]}),
        // Forwarded, with its own text.
        json!({"forward_origin":{"type":"hidden_user","sender_user_name":"X","date":AT},"text":"https://f.test"}),
        // An inline bot's buttons.
        json!({"via_bot":{"id":5,"is_bot":true,"first_name":"B"},"text":"點下面","reply_markup":{"inline_keyboard":[[{"text":"去","url":"https://b.test"}]]}}),
        json!({"text":"登入","reply_markup":{"inline_keyboard":[[{"text":"x","login_url":{"url":"https://l.test"}}]]}}),
        // A poll's question and options (options carry no link entities).
        json!({"poll":{"id":"1","question":"去 https://q.test 嗎","options":[{"text":"好","voter_count":0},{"text":"不","voter_count":0}]}}),
        json!({"poll":{"id":"2","question":"選一個","options":[{"text":"shop.vip","voter_count":0},{"text":"不","voter_count":0}]}}),
        // A quote of another message, and a message replied to from
        // elsewhere with a link preview or a poll.
        json!({"text":"同意","quote":{"text":"看 https://quote.test","position":0}}),
        json!({"text":"嗯","external_reply":{"origin":{"type":"hidden_user","sender_user_name":"X","date":AT},"link_preview_options":{"url":"https://ext.test"}}}),
        json!({"text":"嗯","external_reply":{"origin":{"type":"hidden_user","sender_user_name":"X","date":AT},"poll":{"id":"3","question":"t.me/p","options":[]}}}),
        // A link preview drawn from a link.
        json!({"text":"看","link_preview_options":{"url":"https://preview.test"}}),
    ];
    let count = cases.len() as i64;
    for (i, extra) in cases.into_iter().enumerate() {
        e.handle(&group_message(i as i64 + 1, MEMBER, extra), AT)
            .await?;
    }
    // A link put in by an edit.
    e.handle(
        &edited_message(100, MEMBER, json!({"text":"改成 https://e.test"})),
        AT,
    )
    .await?;
    // Not links: words, numbers, file names and e-mail addresses (the
    // platform marks those as e-mail, not as links; provisional, 09-29).
    for (id, text) in [
        (101, "今天 3.14 元，e.g. 不行"),
        (102, "看 readme.md 和 main.rs"),
        (103, "版本 1.2.3"),
        (104, "hello.world"),
        (106, "我的邮箱 abc@gmail.com"),
        (107, "寫信 john.me@163.com 或 A-B@Shop.VIP"),
    ] {
        e.handle(&group_message(id, MEMBER, json!({"text":text})), AT)
            .await?;
    }
    // The linked channel's own post keeps its buttons (頻道自動按鈕).
    e.handle(
        &group_message(
            105,
            777_000,
            json!({"is_automatic_forward":true,"sender_chat":{"id":-1_005_550_000_001_i64,"type":"channel"},
                "text":"新帖","reply_markup":{"inline_keyboard":[[{"text":"廣告","url":"https://ad.test"}]]}}),
        ),
        AT,
    )
    .await?;
    let mut expected: Vec<(i64, i64)> = (1..=count).map(|m| (m, AT)).collect();
    expected.push((100, AT));
    assert_eq!(deletions(&e).await?, expected);
    // The whitelist still exempts, and so does an open door.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![MEMBER],
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(
            200,
            MEMBER,
            json!({"poll":{"id":"4","question":"https://w.test","options":[]}}),
        ),
        AT,
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            open_until: AT + 600,
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &group_message(
            201,
            ADMIN,
            json!({"text":"x","reply_markup":{"inline_keyboard":[[{"text":"去","url":"https://b.test"}]]}}),
        ),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, expected);
    Ok(())
}

#[tokio::test]
async fn administrators_links_go_too_once_the_group_says_so() -> Result<()> {
    // 10-19 (the user: 「連結自動刪除的功能也要能對管理員發出的連結生效，然後
    // 一樣設置成可選擇是否開啟」): off unless switched on.
    let (e, _) = setup().await?;
    assert!(!CleanupSettings::default().admin_links);
    owner_reads(&e, "zh-TW").await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            photos: true,
            links: true,
            hidden_links: true,
            after: 15,
            whitelist: vec![99],
            ..Default::default()
        },
    )
    .await?;
    // The switch sits on the anti-spam page under the two link items.
    let page = e
        .handle(&callback(1, OWNER, &format!("m:{CHAT}:spam")), AT)
        .await?;
    let shown = page_of(&page);
    assert!(
        shown.contains("❌ 管理員的連結也刪除")
            && shown.contains(&format!("f:{CHAT}:cleanup:admin_links:@spam")),
        "{shown}"
    );
    e.handle(
        &callback(2, OWNER, &format!("f:{CHAT}:cleanup:admin_links:@spam")),
        AT,
    )
    .await?;
    let stored: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    assert!(stored.admin_links);
    let mut anonymous = json!({"text":"https://anon.test"});
    anonymous["sender_chat"] = json!({"id":CHAT,"type":"supergroup","title":"測試群"});
    let cases = [
        // An administrator's link and hidden link, the owner's link, an
        // anonymous administrator's link: each goes after the delay.
        (11, ADMIN, json!({"text":"看 https://example.test"})),
        (
            12,
            ADMIN,
            json!({"text":"點這裡","entities":[{"type":"text_link","offset":0,"length":3,"url":"https://x.y"}]}),
        ),
        (13, OWNER, json!({"text":"https://owner.test"})),
        (14, 1_087_968_824, anonymous),
        // A photo whose caption carries a link goes for the link…
        (
            15,
            ADMIN,
            json!({"photo":[{"file_id":"p"}],"caption":"https://cap.test"}),
        ),
        // …a plain photo and plain text stay: only links lose the pass.
        (16, ADMIN, json!({"photo":[{"file_id":"p"}]})),
        (17, ADMIN, json!({"text":"大家好"})),
        // The 白名單 still passes an administrator on it by (99 is one).
        (18, 99, json!({"text":"https://listed.test"})),
        // A member's link goes as before.
        (19, MEMBER, json!({"text":"https://member.test"})),
    ];
    for (id, from, extra) in cases {
        e.handle(&group_message(id, from, extra), AT).await?;
    }
    let due = deletions(&e).await?;
    assert_eq!(
        due,
        [11, 12, 13, 14, 15, 19].map(|m| (m, AT + 15)).to_vec(),
        "{due:?}"
    );
    // Switched off again, an administrator's link stays.
    e.handle(
        &callback(3, OWNER, &format!("f:{CHAT}:cleanup:admin_links:@spam")),
        AT,
    )
    .await?;
    e.handle(
        &group_message(20, ADMIN, json!({"text":"https://again.test"})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, due);
    Ok(())
}

#[tokio::test]
async fn link_lockdown_and_link_blocking_take_administrators_in_by_their_own_switch() -> Result<()>
{
    // 10-19 (the user: 「屏蔽連結和連結封鎖也各加一個『管理員也適用』的開關，
    // 預設關」).
    let (e, api) = setup().await?;
    assert!(!LinkBlockSettings::default().admins);
    assert!(!gouer::moderation::rules::SpamSettings::default().admin_links);
    owner_reads(&e, "zh-TW").await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "cleanup",
        &CleanupSettings {
            whitelist: vec![99],
            ..Default::default()
        },
    )
    .await?;
    e.db.put_settings(
        &scope,
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    // Off: the lockdown passes an administrator by, as before.
    e.handle(
        &group_message(1, ADMIN, json!({"text":"https://a.test"})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![]);
    // The switch sits on 連結設定, under the lockdown's own.
    let page = page_of(
        &e.handle(&callback(2, OWNER, &format!("m:{CHAT}:spam:link")), AT)
            .await?,
    );
    assert!(
        page.contains("管理員也適用: ❌ 關閉")
            && page.contains(&format!("f:{CHAT}:linkblock:admins:@spam/link")),
        "{page}"
    );
    e.handle(
        &callback(3, OWNER, &format!("f:{CHAT}:linkblock:admins:@spam/link")),
        AT,
    )
    .await?;
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert!(block.admins);
    // On: an administrator's link and the owner's go at once; the 白名單
    // (99 is an administrator on it) still passes its members by.
    for (id, from) in [(4, ADMIN), (5, OWNER), (6, 99)] {
        e.handle(
            &group_message(id, from, json!({"text":"https://b.test"})),
            AT,
        )
        .await?;
    }
    assert_eq!(deletions(&e).await?, vec![(4, AT), (5, AT)]);

    // 屏蔽連結: the lockdown off, the anti-spam rule with a mute penalty.
    e.db.put_settings(&scope, "linkblock", &LinkBlockSettings::default())
        .await?;
    e.db.put_settings(
        &scope,
        "spam",
        &json!({"enabled":true,"links":true,"penalty":"mute","allowed_domains":["ok.test"]}),
    )
    .await?;
    e.handle(
        &group_message(7, ADMIN, json!({"text":"https://c.test"})),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![(4, AT), (5, AT)]);
    let page = page_of(
        &e.handle(&callback(8, OWNER, &format!("m:{CHAT}:spam")), AT)
            .await?,
    );
    assert!(
        page.contains("❌ 屏蔽連結對管理員也適用")
            && page.contains(&format!("f:{CHAT}:spam:admin_links")),
        "{page}"
    );
    e.handle(
        &callback(9, OWNER, &format!("f:{CHAT}:spam:admin_links")),
        AT,
    )
    .await?;
    api.calls.lock().unwrap().clear();
    // On: an administrator's link goes at once, without the mute Telegram
    // would refuse; a link to an allowed domain stays. The listed
    // administrator's goes too: the 白名單 passes spam by only once its
    // spam switch is ticked.
    e.handle(
        &group_message(10, ADMIN, json!({"text":"https://d.test"})),
        AT,
    )
    .await?;
    e.handle(
        &group_message(11, ADMIN, json!({"text":"https://ok.test/x"})),
        AT,
    )
    .await?;
    e.handle(&group_message(12, 99, json!({"text":"https://e.test"})), AT)
        .await?;
    assert_eq!(
        deletions(&e).await?,
        vec![(4, AT), (5, AT), (10, AT), (12, AT)]
    );
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| method == "restrictChatMember"),
        "an administrator is never muted"
    );
    // The 白名單's spam switch ticked: the listed administrator keeps theirs.
    e.db.put_settings(
        &scope,
        "cleanup",
        &CleanupSettings {
            whitelist: vec![99],
            exempt_spam: true,
            ..Default::default()
        },
    )
    .await?;
    e.handle(&group_message(13, 99, json!({"text":"https://f.test"})), AT)
        .await?;
    // While the door is open no link rule removes an administrator's link.
    let open = LinkBlockSettings {
        open_until: AT + 600,
        ..Default::default()
    };
    e.db.put_settings(&scope, "linkblock", &open).await?;
    e.handle(
        &group_message(14, ADMIN, json!({"text":"https://g.test"})),
        AT,
    )
    .await?;
    assert_eq!(
        deletions(&e).await?,
        vec![(4, AT), (5, AT), (10, AT), (12, AT)]
    );
    Ok(())
}
