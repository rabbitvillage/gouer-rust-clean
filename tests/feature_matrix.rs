//! Feature matrix (09-28 full test pass): the rules and commands no other
//! test exercised case by case. Every anti-spam sub-rule and every speak rule
//! with its positive and negative case, banned words and their penalty, the
//! open/close words end to end, the channel's automatic buttons, the
//! captcha (驗證碼, which replaced the image choice on 09-28) and both timeout
//! outcomes, and the group commands' replies. This binary sets up no WebApp
//! (WEBAPP_URL), which is how WebApp's lock and fallback are tested here.
use anyhow::Result;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::{
        group,
        message::{AutoButtons, Toggle},
    },
    db::Database,
    model::{Effect, Update, User},
    moderation::{
        auth,
        rules::{Penalty, SpamSettings, SpeakSettings, WordsSettings},
        webapp,
    },
    runtime,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const CHANNEL: i64 = -100777;
const REQUIRED: i64 = -100555;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// Members with a profile photo.
    photos: Mutex<HashSet<i64>>,
    /// Members of the required channel.
    subscribers: Mutex<HashSet<i64>>,
    /// Member records that differ from the usual ones (see `getChatMember`).
    members: Mutex<HashMap<i64, Value>>,
}
impl Api {
    fn member(&self, id: i64, record: Value) {
        self.members.lock().unwrap().insert(id, record);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                if body["chat_id"] == REQUIRED {
                    return Ok(if self.subscribers.lock().unwrap().contains(&user) {
                        json!({"status":"member","user":{"id":user}})
                    } else {
                        json!({"status":"left","user":{"id":user}})
                    });
                }
                if let Some(record) = self.members.lock().unwrap().get(&user) {
                    return Ok(record.clone());
                }
                match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | BOT => {
                        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"can_pin_messages":true,"user":{"id":user}})
                    }
                    _ => json!({"status":"member","user":{"id":user}}),
                }
            }
            "getUserProfilePhotos" => {
                let user = body["user_id"].as_i64().unwrap();
                json!({"total_count": i64::from(self.photos.lock().unwrap().contains(&user)),"photos":[]})
            }
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"Matrix","permissions":{"can_send_messages":true,"can_send_photos":true,"can_invite_users":true}})
            }
            "sendMessage" => json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}}),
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
        bot_id: BOT,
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
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    Ok((e, api))
}
/// A group message; `extra` fields are merged into it.
fn group_message(id: i64, from: Value, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":from,"text":"hello there"});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn member(id: i64) -> Value {
    json!({"id":id,"first_name":"Mem","last_name":"Ber","username":format!("user{id}")})
}
fn spam_deleted(effects: &[Effect], module: &str) -> bool {
    effects
        .iter()
        .any(|x| x.method == "deleteMessage" && x.body["_automatic_moderation"]["module"] == module)
}
fn texts(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str().or(x.body["caption"].as_str()))
        .collect::<Vec<_>>()
        .join("|")
}
/// Run every due job, as the job runner would.
async fn run_jobs(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        runtime::execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
async fn queued(e: &Engine, prefix: &str) -> Result<Vec<Effect>> {
    let bodies: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{prefix}%"))
        .fetch_all(&e.db.pool)
        .await?;
    bodies
        .iter()
        .map(|b| Ok(serde_json::from_str(b)?))
        .collect()
}

#[tokio::test]
async fn every_anti_spam_rule_catches_its_case_and_nothing_else() -> Result<()> {
    let (e, _) = setup().await?;
    let base = SpamSettings {
        enabled: true,
        executables: false,
        mentions_limit: 0,
        flood_limit: 0,
        penalty: Penalty::Delete,
        ..Default::default()
    };
    let mention = |n: usize| -> Value {
        json!(
            (0..n)
                .map(|i| json!({"type":"mention","offset":i*3,"length":2}))
                .collect::<Vec<_>>()
        )
    };
    // (rule switched on, message fields, caught?)
    let cases: Vec<(&str, SpamSettings, Value, bool)> = vec![
        (
            "contact",
            SpamSettings {
                contacts: true,
                ..base.clone()
            },
            json!({"contact":{"phone_number":"+100","first_name":"X"}}),
            true,
        ),
        (
            "location",
            SpamSettings {
                locations: true,
                ..base.clone()
            },
            json!({"location":{"latitude":1.0,"longitude":2.0}}),
            true,
        ),
        (
            "venue",
            SpamSettings {
                locations: true,
                ..base.clone()
            },
            json!({"venue":{"title":"Shop"}}),
            true,
        ),
        (
            "forward",
            SpamSettings {
                forwards: true,
                ..base.clone()
            },
            json!({"forward_origin":{"type":"user","sender_user":{"id":7},"date":AT}}),
            true,
        ),
        (
            "channel persona",
            SpamSettings {
                channels: true,
                ..base.clone()
            },
            json!({"sender_chat":{"id":-100888,"type":"channel"}}),
            true,
        ),
        (
            "anonymous admin is the group itself",
            SpamSettings {
                channels: true,
                ..base.clone()
            },
            json!({"sender_chat":{"id":CHAT,"type":"supergroup"}}),
            false,
        ),
        (
            "external reply",
            SpamSettings {
                external_replies: true,
                ..base.clone()
            },
            json!({"external_reply":{"origin":{"type":"user"}}}),
            true,
        ),
        (
            "executable",
            SpamSettings {
                executables: true,
                ..base.clone()
            },
            json!({"document":{"file_id":"f","file_name":"Setup.APK"}}),
            true,
        ),
        (
            "ordinary document",
            SpamSettings {
                executables: true,
                ..base.clone()
            },
            json!({"document":{"file_id":"f","file_name":"report.pdf"}}),
            false,
        ),
        (
            "too many mentions",
            SpamSettings {
                mentions_limit: 5,
                ..base.clone()
            },
            json!({"text":"@a @b @c @d @e @f","entities":mention(6)}),
            true,
        ),
        (
            "mentions at the limit",
            SpamSettings {
                mentions_limit: 5,
                ..base.clone()
            },
            json!({"text":"@a @b @c @d @e","entities":mention(5)}),
            false,
        ),
        (
            "link",
            SpamSettings {
                links: true,
                ..base.clone()
            },
            json!({"text":"see https://evil.com/x"}),
            true,
        ),
        (
            "bare www link",
            SpamSettings {
                links: true,
                ..base.clone()
            },
            json!({"text":"visit www.evil.com"}),
            true,
        ),
        (
            "hidden link",
            SpamSettings {
                links: true,
                ..base.clone()
            },
            json!({"text":"click","entities":[{"type":"text_link","offset":0,"length":5,"url":"https://evil.com"}]}),
            true,
        ),
        (
            "allowed domain",
            SpamSettings {
                links: true,
                allowed_domains: vec!["example.com".into()],
                ..base.clone()
            },
            json!({"text":"see https://example.com/a"}),
            false,
        ),
        (
            "allowed subdomain",
            SpamSettings {
                links: true,
                allowed_domains: vec!["example.com".into()],
                ..base.clone()
            },
            json!({"text":"see https://docs.example.com/a"}),
            false,
        ),
        (
            "look-alike domain",
            SpamSettings {
                links: true,
                allowed_domains: vec!["example.com".into()],
                ..base.clone()
            },
            json!({"text":"see https://evilexample.com/a"}),
            true,
        ),
        (
            "one bad link among good ones",
            SpamSettings {
                links: true,
                allowed_domains: vec!["example.com".into()],
                ..base.clone()
            },
            json!({"text":"https://example.com https://evil.com"}),
            true,
        ),
        (
            "plain text",
            SpamSettings {
                links: true,
                contacts: true,
                forwards: true,
                ..base.clone()
            },
            json!({"text":"just chatting"}),
            false,
        ),
    ];
    let mut id = 1;
    for (name, settings, extra, caught) in cases {
        e.db.put_settings(&e.scope(CHAT), "spam", &settings).await?;
        let member_effects = e
            .handle(&group_message(id, member(MEMBER), extra.clone()), AT)
            .await?;
        assert_eq!(spam_deleted(&member_effects, "spam"), caught, "{name}");
        // The same content from an administrator is never punished.
        let admin_effects = e
            .handle(&group_message(id + 1, member(ADMIN), extra.clone()), AT)
            .await?;
        assert!(!spam_deleted(&admin_effects, "spam"), "{name}: admin");
        // With anti-spam off, nothing is caught.
        let off = SpamSettings {
            enabled: false,
            ..settings
        };
        e.db.put_settings(&e.scope(CHAT), "spam", &off).await?;
        let off_effects = e
            .handle(&group_message(id + 2, member(MEMBER), extra), AT)
            .await?;
        assert!(!spam_deleted(&off_effects, "spam"), "{name}: off");
        id += 3;
    }
    // A visiting bot's own messages.
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            bots: true,
            ..base.clone()
        },
    )
    .await?;
    let visitor = json!({"id":55,"is_bot":true,"first_name":"Spammer","username":"spam_bot"});
    assert!(spam_deleted(
        &e.handle(&group_message(200, visitor, json!({})), AT)
            .await?,
        "spam"
    ));
    assert!(!spam_deleted(
        &e.handle(&group_message(201, member(MEMBER), json!({})), AT)
            .await?,
        "spam"
    ));
    // Flooding: more than 3 messages within 10 seconds.
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            flood_limit: 3,
            flood_window: 10,
            ..base.clone()
        },
    )
    .await?;
    for n in 0..3 {
        let quiet = e
            .handle(&group_message(300 + n, member(43), json!({})), AT)
            .await?;
        assert!(
            !spam_deleted(&quiet, "spam"),
            "message {n} within the limit"
        );
    }
    assert!(spam_deleted(
        &e.handle(&group_message(303, member(43), json!({})), AT)
            .await?,
        "spam"
    ));
    let mut later = group_message(304, member(43), json!({}));
    later.message.as_mut().unwrap().date = AT + 30;
    assert!(
        !spam_deleted(&e.handle(&later, AT + 30).await?, "spam"),
        "a new window"
    );
    Ok(())
}

#[tokio::test]
async fn every_speak_rule_requires_what_it_names() -> Result<()> {
    let (e, api) = setup().await?;
    api.photos.lock().unwrap().insert(MEMBER);
    api.subscribers.lock().unwrap().insert(MEMBER);
    let base = SpeakSettings {
        enabled: true,
        penalty: Penalty::Delete,
        ..Default::default()
    };
    let complete = json!({"id":MEMBER,"first_name":"Mem","last_name":"Ber","username":"member42","is_premium":true});
    let cases: Vec<(&str, SpeakSettings, Value, bool)> = vec![
        (
            "no last name",
            SpeakSettings {
                require_last_name: true,
                ..base.clone()
            },
            json!({"id":44,"first_name":"Solo"}),
            true,
        ),
        (
            "has a last name",
            SpeakSettings {
                require_last_name: true,
                ..base.clone()
            },
            complete.clone(),
            false,
        ),
        (
            "no username",
            SpeakSettings {
                require_username: true,
                ..base.clone()
            },
            json!({"id":44,"first_name":"A","last_name":"B"}),
            true,
        ),
        (
            "has a username",
            SpeakSettings {
                require_username: true,
                ..base.clone()
            },
            complete.clone(),
            false,
        ),
        (
            "not premium",
            SpeakSettings {
                require_premium: true,
                ..base.clone()
            },
            json!({"id":44,"first_name":"A"}),
            true,
        ),
        (
            "premium",
            SpeakSettings {
                require_premium: true,
                ..base.clone()
            },
            complete.clone(),
            false,
        ),
        (
            "no profile photo",
            SpeakSettings {
                require_photo: true,
                ..base.clone()
            },
            json!({"id":44,"first_name":"A"}),
            true,
        ),
        (
            "has a profile photo",
            SpeakSettings {
                require_photo: true,
                ..base.clone()
            },
            complete.clone(),
            false,
        ),
        (
            "not in the required channel",
            SpeakSettings {
                required_channels: vec![REQUIRED],
                ..base.clone()
            },
            json!({"id":44,"first_name":"A"}),
            true,
        ),
        (
            "in the required channel",
            SpeakSettings {
                required_channels: vec![REQUIRED],
                ..base.clone()
            },
            complete.clone(),
            false,
        ),
    ];
    for (n, (name, settings, from, caught)) in cases.into_iter().enumerate() {
        let id = n as i64 * 2 + 1;
        e.db.put_settings(&e.scope(CHAT), "speak", &settings)
            .await?;
        let effects = e.handle(&group_message(id, from, json!({})), AT).await?;
        assert_eq!(spam_deleted(&effects, "speak"), caught, "{name}");
        // Administrators are exempt, whatever they lack.
        let admin = e
            .handle(
                &group_message(id + 1, json!({"id":ADMIN,"first_name":"Adm"}), json!({})),
                AT,
            )
            .await?;
        assert!(!spam_deleted(&admin, "speak"), "{name}: admin");
    }
    Ok(())
}

#[tokio::test]
async fn banned_words_follow_case_and_carry_the_penalty() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let mut words = WordsSettings {
        enabled: true,
        words: vec!["BuyNow".into(), "代開發票".into()],
        penalty: Penalty::Mute,
        mute_seconds: 3600,
        ..Default::default()
    };
    e.db.put_settings(&scope, "words", &words).await?;
    let effects = e
        .handle(
            &group_message(1, member(MEMBER), json!({"text":"click buynow today"})),
            AT,
        )
        .await?;
    assert!(
        spam_deleted(&effects, "words"),
        "case-insensitive by default"
    );
    let mute = effects
        .iter()
        .find(|x| x.method == "restrictChatMember")
        .expect("the mute");
    assert_eq!(mute.body["user_id"], MEMBER);
    assert_eq!(mute.body["until_date"], AT + 3600);
    assert!(spam_deleted(
        &e.handle(
            &group_message(2, member(MEMBER), json!({"text":"专业代開發票"})),
            AT
        )
        .await?,
        "words"
    ));
    words.case_sensitive = true;
    e.db.put_settings(&scope, "words", &words).await?;
    assert!(!spam_deleted(
        &e.handle(
            &group_message(3, member(MEMBER), json!({"text":"buynow"})),
            AT
        )
        .await?,
        "words"
    ));
    assert!(spam_deleted(
        &e.handle(
            &group_message(4, member(MEMBER), json!({"text":"BuyNow!"})),
            AT
        )
        .await?,
        "words"
    ));
    // Captions count as text.
    assert!(spam_deleted(
        &e.handle(
            &group_message(5, member(MEMBER), json!({"text":null,"caption":"BuyNow","photo":[{"file_id":"p","width":1,"height":1}]})),
            AT
        )
        .await?,
        "words"
    ));
    words.enabled = false;
    e.db.put_settings(&scope, "words", &words).await?;
    assert!(!spam_deleted(
        &e.handle(
            &group_message(6, member(MEMBER), json!({"text":"BuyNow"})),
            AT
        )
        .await?,
        "words"
    ));
    Ok(())
}

#[tokio::test]
async fn the_open_and_close_words_close_the_group_for_members_only() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "toggle",
        &Toggle {
            enabled: true,
            open_word: "開群".into(),
            close_word: "關群".into(),
            ..Default::default()
        },
    )
    .await?;
    // A member typing the word is just chatting.
    e.handle(
        &group_message(1, member(MEMBER), json!({"text":"關群"})),
        AT,
    )
    .await?;
    run_jobs(&e, AT).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    assert!(!group::blocks(&e.db, &scope, false, AT).await?);
    // An administrator closes it: messages stop once the platform confirmed.
    e.handle(&group_message(2, member(ADMIN), json!({"text":"關群"})), AT)
        .await?;
    run_jobs(&e, AT).await?;
    let closed = api.calls("setChatPermissions");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["permissions"]["can_send_messages"], false);
    assert!(group::blocks(&e.db, &scope, false, AT + 1).await?);
    let effects = e
        .handle(
            &group_message(3, member(MEMBER), json!({"text":"anyone?"})),
            AT + 1,
        )
        .await?;
    assert!(
        effects
            .iter()
            .any(|x| x.method == "deleteMessage" && x.body.get("_group_delete").is_some())
    );
    // Administrators still speak; the open word restores the group.
    let admin = e
        .handle(
            &group_message(4, member(ADMIN), json!({"text":"開群"})),
            AT + 2,
        )
        .await?;
    assert!(!admin.iter().any(|x| x.method == "deleteMessage"));
    run_jobs(&e, AT + 2).await?;
    let opened = api.calls("setChatPermissions");
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1]["permissions"]["can_send_messages"], true);
    assert!(!group::blocks(&e.db, &scope, false, AT + 3).await?);
    Ok(())
}

#[tokio::test]
async fn channel_posts_get_the_automatic_buttons() -> Result<()> {
    let (e, _) = setup().await?;
    e.bind(CHANNEL, OWNER).await?;
    let post = |id: i64| -> Update {
        serde_json::from_value(json!({"update_id":id,"channel_post":{"message_id":id,"date":AT,"chat":{"id":CHANNEL,"type":"channel","title":"News"},"text":"today's post"}})).unwrap()
    };
    // Off: the post is left alone.
    assert!(e.handle(&post(1), AT).await?.is_empty());
    let buttons = vec![vec![
        json!({"text":"官網","url":"https://example.com"}),
        json!({"text":"客服","url":"https://t.me/help"}),
    ]];
    e.db.put_settings(
        &e.scope(CHANNEL),
        "autobutton",
        &AutoButtons {
            enabled: true,
            buttons: buttons.clone(),
        },
    )
    .await?;
    let effects = e.handle(&post(2), AT).await?;
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].method, "editMessageReplyMarkup");
    assert_eq!(effects[0].body["message_id"], 2);
    assert_eq!(
        effects[0].body["reply_markup"]["inline_keyboard"],
        json!(buttons)
    );
    // Switched on with no buttons: nothing, and the page refuses that setting.
    e.db.put_settings(
        &e.scope(CHANNEL),
        "autobutton",
        &AutoButtons {
            enabled: true,
            buttons: vec![],
        },
    )
    .await?;
    assert!(e.handle(&post(3), AT).await?.is_empty());
    Ok(())
}

/// 驗證碼 replaced 圖片 (09-28): a picture of four characters, typed in the
/// member's private chat instead of picked among four buttons.
#[tokio::test]
async fn captcha_is_a_real_picture_and_timeouts_ban_or_release() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let settings = auth::Settings {
        enabled: true,
        mode: auth::Mode::Captcha,
        timeout_seconds: 120,
        timeout_ban: true,
        ..Default::default()
    };
    let user = |id: i64| User {
        id,
        first_name: "New".into(),
        ..serde_json::from_value(json!({"id":id,"first_name":"New"})).unwrap()
    };
    let info = auth::StartInfo {
        username: "test_bot".into(),
        title: "Matrix".into(),
        ..Default::default()
    };
    auth::start_with(
        &e.db,
        &scope,
        &user(MEMBER),
        CHAT,
        false,
        &settings,
        json!({}),
        AT,
        &info,
    )
    .await?;
    let code = nonce(&e, MEMBER).await?;
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let methods: Vec<&str> = started.iter().map(|x| x.method.as_str()).collect();
    assert_eq!(methods, vec!["restrictChatMember", "sendMessage"]);
    // The group only gets a notice linking to the private chat.
    assert!(
        started[1].body["reply_markup"]
            .to_string()
            .contains(&format!("start=v_{CHAT}_{code}"))
    );
    // The picture, once the member followed the link.
    let challenge = auth::open(&e.db, &scope, MEMBER, &code, AT + 1)
        .await?
        .expect("the member's own challenge");
    let photo = auth::private_content(CHAT, &challenge, "Matrix", "zh-TW", AT + 1)?;
    assert_eq!(photo.method, "sendPhoto");
    assert_eq!(photo.body["chat_id"], MEMBER);
    let png = STANDARD.decode(photo.body["_upload"]["base64"].as_str().unwrap())?;
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "a real PNG picture");
    assert!(
        challenge.answer.len() == 4
            && challenge
                .answer
                .chars()
                .all(|c| "23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(c))
    );
    // Nothing to pick: one 🔄 button, and the code is typed.
    let buttons = photo.body["reply_markup"]["inline_keyboard"].to_string();
    assert!(buttons.contains(&format!("vr:{CHAT}:{code}")) && !buttons.contains("\"v:"));
    assert!(photo.body["caption"].as_str().unwrap().contains("4 個字元"));
    // Timed out with the ban on: banned and not released; told in private.
    auth::expire(&e.db, &scope, MEMBER, &code, AT + 121).await?;
    let expired = queued(&e, &format!("{}:verify-expire:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(
        expired
            .iter()
            .map(|x| x.method.as_str())
            .collect::<Vec<_>>(),
        vec!["banChatMember", "sendMessage"]
    );
    assert_eq!(expired[1].body["chat_id"], MEMBER);
    // Without it: removed, then let back in (a kick).
    let lenient = auth::Settings {
        timeout_ban: false,
        ..settings
    };
    auth::start(
        &e.db,
        &scope,
        &user(43),
        CHAT,
        false,
        &lenient,
        json!({}),
        AT,
    )
    .await?;
    auth::expire(&e.db, &scope, 43, &nonce(&e, 43).await?, AT + 121).await?;
    let kicked = queued(&e, &format!("{}:verify-expire:{CHAT}:43", e.tenant)).await?;
    assert_eq!(
        kicked.iter().map(|x| x.method.as_str()).collect::<Vec<_>>(),
        vec!["banChatMember", "unbanChatMember"]
    );
    // Not yet due: nothing happens.
    auth::start(
        &e.db,
        &scope,
        &user(44),
        CHAT,
        false,
        &lenient,
        json!({}),
        AT,
    )
    .await?;
    auth::expire(&e.db, &scope, 44, &nonce(&e, 44).await?, AT + 60).await?;
    assert!(
        queued(&e, &format!("{}:verify-expire:{CHAT}:44", e.tenant))
            .await?
            .is_empty()
    );
    Ok(())
}
async fn nonce(e: &Engine, user: i64) -> Result<String> {
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?;
    Ok(serde_json::from_str::<Value>(&body)?["nonce"]
        .as_str()
        .unwrap()
        .to_owned())
}

#[tokio::test]
async fn every_group_command_answers() -> Result<()> {
    let (e, _) = setup().await?;
    let command = |id: i64, from: i64, text: &str| {
        group_message(
            id,
            member(from),
            json!({"text":text,"entities":[{"type":"bot_command","offset":0,"length":text.split(' ').next().unwrap().len()}]}),
        )
    };
    // Some chat to count.
    for id in 1..=3 {
        e.handle(&group_message(id, member(MEMBER), json!({"text":"hi"})), AT)
            .await?;
    }
    // 10-01: a member's /help lists what members use, not the management
    // commands.
    let help = texts(&e.handle(&command(10, MEMBER, "/help"), AT).await?);
    for listed in ["/points_rank", "/stat_week", "/invite_rank"] {
        assert!(help.contains(listed), "{listed}: {help}");
    }
    for hidden in ["/bind", "/mute", "/reaction"] {
        assert!(!help.contains(hidden), "{hidden}: {help}");
    }
    let id = texts(&e.handle(&command(11, MEMBER, "/id"), AT).await?);
    assert!(
        id.contains(&MEMBER.to_string()) && id.contains(&CHAT.to_string()),
        "{id}"
    );
    let today = texts(&e.handle(&command(12, MEMBER, "/stats"), AT).await?);
    // Three chats plus /help, /id and this command: commands count as speech.
    assert!(today.contains("Mem Ber — 6"), "{today}");
    let week = texts(&e.handle(&command(13, MEMBER, "/stat_week"), AT).await?);
    assert!(week.contains("Mem"), "{week}");
    let mine = texts(&e.handle(&command(14, MEMBER, "/stat"), AT).await?);
    assert!(mine.contains("今日") && mine.contains("本月"), "{mine}");
    let invites = texts(&e.handle(&command(15, MEMBER, "/invite_rank"), AT).await?);
    assert!(!invites.is_empty());
    let rank = e.handle(&command(16, MEMBER, "/points_rank"), AT).await?;
    assert!(!rank.is_empty());
    // Group-only commands are refused in private chat.
    let private: Update = serde_json::from_value(
        json!({"update_id":17,"message":{"message_id":17,"date":AT,"chat":{"id":MEMBER,"type":"private"},"from":member(MEMBER),"text":"/points_rank","entities":[{"type":"bot_command","offset":0,"length":12}]}}),
    )?;
    assert!(e.handle(&private, AT).await.is_err());
    // The reaction test is an administrator's.
    assert!(
        texts(
            &e.handle(&command(18, MEMBER, "/reaction"), AT)
                .await
                .unwrap_or_default()
        )
        .is_empty()
    );
    e.handle(&command(19, ADMIN, "/reaction"), AT).await?;
    let started: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM reaction_tests WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(started, 1);
    Ok(())
}

#[tokio::test]
async fn a_sum_challenge_allows_retries_until_right_and_only_for_the_newcomer() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let settings = auth::Settings {
        enabled: true,
        mode: auth::Mode::Math,
        ..Default::default()
    };
    let newcomer: User = serde_json::from_value(json!({"id":MEMBER,"first_name":"New"}))?;
    let original = json!({"can_send_messages":true,"can_send_photos":true});
    auth::start(
        &e.db,
        &scope,
        &newcomer,
        CHAT,
        false,
        &settings,
        original.clone(),
        AT,
    )
    .await?;
    let prompt = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    let question = prompt[1].body["text"].as_str().unwrap().to_owned();
    let options: Vec<i64> = prompt[1].body["reply_markup"]["inline_keyboard"][0]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["text"].as_str().unwrap().parse().unwrap())
        .collect();
    // The question's own sum picks the right button; it comes after the
    // newcomer's name, a mention that carries their id (10-04).
    assert!(question.starts_with(&format!("<a href=\"tg://user?id={MEMBER}\">New</a> ")));
    let digits: Vec<i64> = question
        .rsplit("</a>")
        .next()
        .unwrap()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    let answer = digits[0] + digits[1];
    let right = options
        .iter()
        .position(|o| *o == answer)
        .expect("the answer is offered");
    let wrong = (right + 1) % options.len();
    let code = nonce(&e, MEMBER).await?;
    // Someone else cannot answer for the newcomer.
    assert!(
        auth::answer(&e.db, &scope, 43, MEMBER, &code, right, AT + 5)
            .await
            .is_err()
    );
    // A wrong answer keeps the challenge open and the newcomer silenced.
    assert!(!auth::answer(&e.db, &scope, MEMBER, MEMBER, &code, wrong, AT + 6).await?);
    assert!(auth::pending(&e.db, &scope, MEMBER).await?);
    let blocked = e
        .handle(
            &group_message(1, json!({"id":MEMBER,"first_name":"New"}), json!({})),
            AT + 7,
        )
        .await?;
    assert!(blocked.iter().any(|x| x.method == "deleteMessage"));
    // The right answer releases with the group's original permissions, once.
    assert!(auth::answer(&e.db, &scope, MEMBER, MEMBER, &code, right, AT + 8).await?);
    let pass = queued(&e, &format!("{}:verify-pass:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(pass.len(), 1);
    assert_eq!(pass[0].method, "restrictChatMember");
    assert_eq!(pass[0].body["permissions"], original);
    assert!(
        auth::answer(&e.db, &scope, MEMBER, MEMBER, &code, right, AT + 9)
            .await
            .is_err()
    );
    // Too late: a fresh challenge cannot be answered after it expired.
    auth::start(
        &e.db,
        &scope,
        &serde_json::from_value(json!({"id":44,"first_name":"Late"}))?,
        CHAT,
        false,
        &settings,
        original,
        AT,
    )
    .await?;
    let late = nonce(&e, 44).await?;
    assert!(
        auth::answer(
            &e.db,
            &scope,
            44,
            44,
            &late,
            0,
            AT + settings.timeout_seconds + 1
        )
        .await
        .is_err()
    );
    Ok(())
}

/// The refusals behind the live inbox's failed updates (09-24 to 09-27, before
/// the three-language error table): each must now reach the person as an
/// explanation, which is what keeps an update from counting as failed.
#[tokio::test]
async fn refusals_that_once_failed_silently_now_explain_themselves() -> Result<()> {
    let (e, _) = setup().await?;
    let click = |id: i64, from: i64, data: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("c{id}"),"from":{"id":from,"first_name":"A"},"data":data,
            "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
    };
    let explained = |error: anyhow::Error| {
        let simplified = gouer::bot::editor::error_text(&error, "zh-CN");
        let english = gouer::bot::editor::error_text(&error, "en");
        assert!(
            simplified.is_some() && english.is_some(),
            "not explained: {error:#}"
        );
        simplified.unwrap()
    };
    // 授權名單 opened by an administrator the owner did not list (1.1).
    gouer::bot::operators::remove(&e.db, &e.tenant, ADMIN).await?;
    let refused = e
        .handle(&click(1, ADMIN, &format!("perm:{CHAT}")), AT)
        .await;
    assert!(explained(refused.expect_err("the owner's list only")).contains("业主授权"));
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, AT).await?;
    // A setting switched by someone without management rights.
    let refused = e
        .handle(
            &click(2, MEMBER, &format!("s:{CHAT}:lottery:enabled:true")),
            AT,
        )
        .await;
    explained(refused.expect_err("members cannot change settings"));
    // A group command with a missing target, in the production path: it is
    // answered and the update is done, not retried.
    let command: Update = serde_json::from_value(
        json!({"update_id":3,"message":{"message_id":3,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":member(ADMIN),"text":"/mute","entities":[{"type":"bot_command","offset":0,"length":5}]}}),
    )?;
    e.process(&command, AT).await?;
    let hint: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:update:3:%", e.tenant))
    .fetch_all(&e.db.pool)
    .await?;
    assert!(hint.iter().any(|b| b.contains("缺少操作對象")), "{hint:?}");
    Ok(())
}

/// Live 09-27: an administrator added a bot as an administrator, the bot was
/// challenged, and its ban was tried at the timeout. The group's own choices
/// are not challenged; what ordinary members bring in still is.
#[tokio::test]
async fn members_the_administrators_bring_in_are_not_challenged() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "verification",
        &auth::Settings {
            enabled: true,
            mode: auth::Mode::Math,
            // The rule of 09-28 (10-03: the switch off).
            admin_added: false,
            ..Default::default()
        },
    )
    .await?;
    let added = |id: i64, by: i64, who: Value, status: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"chat_member":{"chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
            "from":{"id":by,"first_name":"Adder"},"date":AT,
            "old_chat_member":{"status":"left","user":who.clone()},
            "new_chat_member":{"status":status,"user":who}}}))
        .unwrap()
    };
    let challenged = |user: i64| {
        let e = e.clone();
        async move { anyhow::Ok(auth::pending(&e.db, &e.scope(CHAT), user).await?) }
    };
    // The live case: a bot added as an administrator.
    let helper = json!({"id":8001,"is_bot":true,"first_name":"Helper","username":"helper_bot"});
    e.handle(&added(1, OWNER, helper, "administrator"), AT)
        .await?;
    assert!(!challenged(8001).await?);
    // A bot an administrator adds as a plain member, by the service message too.
    let service: Update = serde_json::from_value(
        json!({"update_id":2,"message":{"message_id":2,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":member(ADMIN),
        "new_chat_members":[{"id":8002,"is_bot":true,"first_name":"Tool","username":"tool_bot"}]}}),
    )?;
    e.handle(&service, AT).await?;
    assert!(!challenged(8002).await?);
    // A bot an ordinary member brings in is challenged, as before.
    let stray = json!({"id":8003,"is_bot":true,"first_name":"Stray","username":"stray_bot"});
    e.handle(&added(3, MEMBER, stray, "member"), AT).await?;
    assert!(challenged(8003).await?);
    // People: joining alone, or added by an administrator but not promoted,
    // are challenged; the decision is recorded.
    e.handle(
        &added(4, 8004, json!({"id":8004,"first_name":"Self"}), "member"),
        AT,
    )
    .await?;
    assert!(challenged(8004).await?);
    e.handle(
        &added(5, ADMIN, json!({"id":8005,"first_name":"Friend"}), "member"),
        AT,
    )
    .await?;
    assert!(challenged(8005).await?);
    let trusted: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM verification_decisions WHERE tenant=? AND chat_id=? AND source='trusted_arrival'",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(trusted, 2);
    Ok(())
}

/// 10-03 業主「管理員親自邀請的人不列入入群審核」: whom an administrator
/// adds themselves is not challenged, by either event, nor is whoever an
/// administrator approved the request of; with the switches off, both are.
#[tokio::test]
async fn whom_an_administrator_adds_themselves_is_not_challenged() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let on = auth::Settings {
        enabled: true,
        mode: auth::Mode::Math,
        ..Default::default()
    };
    assert!(on.admin_added);
    e.db.put_settings(&scope, "verification", &on).await?;
    let added = |id: i64, by: i64, user: i64, request: bool| -> Update {
        let who = json!({"id":user,"first_name":"Guest"});
        serde_json::from_value(json!({"update_id":id,"chat_member":{"chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
            "from":{"id":by,"first_name":"Adder"},"date":AT,"via_join_request":request,
            "old_chat_member":{"status":"left","user":who.clone()},
            "new_chat_member":{"status":"member","user":who}}}))
        .unwrap()
    };
    let challenged = |user: i64| {
        let e = e.clone();
        async move { anyhow::Ok(auth::pending(&e.db, &e.scope(CHAT), user).await?) }
    };
    // Added by an administrator: the member update, or the service message.
    e.handle(&added(1, ADMIN, 8301, false), AT).await?;
    assert!(!challenged(8301).await?);
    let service: Update =
        serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":member(OWNER),
        "new_chat_members":[{"id":8302,"first_name":"Guest"}]}}))?;
    e.handle(&service, AT).await?;
    assert!(!challenged(8302).await?);
    let trusted: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM verification_decisions WHERE tenant=? AND chat_id=? AND source='trusted_arrival' AND permitted=1",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(trusted, 2);
    // Added by an ordinary member, joining alone, a request the bot or an
    // ordinary member is named for: challenged as before.
    e.handle(&added(3, MEMBER, 8303, false), AT).await?;
    assert!(challenged(8303).await?);
    e.handle(&added(4, 8304, 8304, false), AT).await?;
    assert!(challenged(8304).await?);
    e.handle(&added(5, e.bot_id, 8305, true), AT).await?;
    assert!(challenged(8305).await?);
    e.handle(&added(6, e.bot_id, 8306, false), AT).await?;
    assert!(challenged(8306).await?);
    // A request an administrator approved themselves: no challenge.
    e.handle(&added(7, ADMIN, 8307, true), AT).await?;
    assert!(!challenged(8307).await?);
    // Their arrival's other notice came first and began a challenge (the
    // service message names nobody): the administrator's approval passes it.
    let service: Update = serde_json::from_value(
        json!({"update_id":8,"message":{"message_id":8,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":{"id":8308,"first_name":"Guest"},
        "new_chat_members":[{"id":8308,"first_name":"Guest"}]}}),
    )?;
    e.handle(&service, AT).await?;
    assert!(challenged(8308).await?);
    e.handle(&added(9, ADMIN, 8308, true), AT).await?;
    let state: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(8308)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(state, "passed");
    let approved: Vec<i64> = sqlx::query_scalar(&e.db.sql(
        "SELECT user_id FROM verification_decisions WHERE tenant=? AND chat_id=? AND source='admin_approved' AND permitted=1 ORDER BY user_id",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(approved, [8307, 8308]);
    // Each switch off: challenged again.
    e.db.put_settings(
        &scope,
        "verification",
        &auth::Settings {
            admin_added: false,
            admin_approved: false,
            ..on
        },
    )
    .await?;
    e.handle(&added(10, ADMIN, 8310, false), AT).await?;
    assert!(challenged(8310).await?);
    e.handle(&added(11, ADMIN, 8311, true), AT).await?;
    assert!(challenged(8311).await?);
    Ok(())
}

/// WebApp (步驟 9) without the deployment's public page (this binary sets up
/// no WEBAPP_URL): the mode shows locked, choosing it is refused with the
/// reason, and a group that has it all the same (导入配置 copies it, or the
/// page went away after it was chosen) gives newcomers a sum instead, on
/// record, with a warning on its page.
/// 10-03 業主「手动放行的账号，不受群组验证影响」: whom an administrator
/// unbans or unmutes by hand is not challenged when they join again, and a
/// challenge they are still answering passes; the bot's own releases, a
/// member leaving a ban behind by themselves, and the switch off, change
/// nothing.
#[tokio::test]
async fn whom_an_administrator_released_by_hand_is_not_challenged_again() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let on = auth::Settings {
        enabled: true,
        mode: auth::Mode::Math,
        ..Default::default()
    };
    assert!(on.manual_release);
    e.db.put_settings(&scope, "verification", &on).await?;
    let changed = |id: i64, by: Value, user: i64, old: Value, new: Value| -> Update {
        let who = json!({"id":user,"first_name":"Newcomer"});
        let mut old = old;
        let mut new = new;
        old["user"] = who.clone();
        new["user"] = who;
        serde_json::from_value(json!({"update_id":id,"chat_member":{"chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
            "from":by,"date":AT+id,"old_chat_member":old,"new_chat_member":new}}))
        .unwrap()
    };
    let joined = |id: i64, user: i64| {
        changed(
            id,
            json!({"id":user,"first_name":"Newcomer"}),
            user,
            json!({"status":"left"}),
            json!({"status":"member"}),
        )
    };
    let challenged = |user: i64| {
        let e = e.clone();
        async move { anyhow::Ok(auth::pending(&e.db, &e.scope(CHAT), user).await?) }
    };
    let bot = json!({"id":e.bot_id,"is_bot":true,"first_name":"Bot"});
    // The bot's own unban (a kick taken back) releases nobody.
    e.handle(
        &changed(
            1,
            bot,
            8101,
            json!({"status":"kicked"}),
            json!({"status":"left"}),
        ),
        AT,
    )
    .await?;
    assert!(!auth::released(&e.db, &scope, 8101).await?);
    e.handle(&joined(2, 8101), AT + 2).await?;
    assert!(challenged(8101).await?);
    // An administrator unbans by hand: joining again, no challenge.
    e.handle(
        &changed(
            3,
            member(ADMIN),
            8102,
            json!({"status":"kicked"}),
            json!({"status":"left"}),
        ),
        AT,
    )
    .await?;
    assert!(auth::released(&e.db, &scope, 8102).await?);
    e.handle(&joined(4, 8102), AT + 4).await?;
    assert!(!challenged(8102).await?);
    let by_hand: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM verification_decisions WHERE tenant=? AND chat_id=? AND user_id=? AND source='manual_release' AND permitted=1",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(8102)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(by_hand, 1);
    // Unmuted by hand while still answering: the challenge passes instead
    // of running out and removing them.
    e.handle(&joined(5, 8103), AT + 5).await?;
    assert!(challenged(8103).await?);
    e.handle(
        &changed(
            6,
            member(ADMIN),
            8103,
            json!({"status":"restricted","is_member":true,"can_send_messages":false}),
            json!({"status":"member"}),
        ),
        AT + 6,
    )
    .await?;
    let state: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(8103)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(state, "passed");
    // The switch off: the record stays, the challenge is back.
    e.db.put_settings(
        &scope,
        "verification",
        &auth::Settings {
            manual_release: false,
            ..on
        },
    )
    .await?;
    e.handle(
        &changed(
            7,
            member(ADMIN),
            8104,
            json!({"status":"kicked"}),
            json!({"status":"left"}),
        ),
        AT,
    )
    .await?;
    e.handle(&joined(8, 8104), AT + 8).await?;
    assert!(challenged(8104).await?);
    Ok(())
}

/// An update handled as the service does: on record, its effects queued,
/// and every job due run.
async fn deliver(e: &Engine, update: &Update, at: i64) -> Result<Vec<Effect>> {
    e.db.receive(&e.tenant, update).await?;
    let effects = e.handle(update, at).await?;
    e.db.complete_update(&e.tenant, update.update_id, &effects)
        .await?;
    run_jobs(e, at).await?;
    Ok(effects)
}
/// What a command said in the group.
fn said(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter(|x| x.method == "sendMessage")
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|")
}

/// 10-03 `/入群`: the 業主 reported members an administrator approved by hand
/// being muted by 入群驗證 right after; whoever may operate the bot lets
/// someone in by hand instead. A challenge under way passes, a join request
/// is approved, a mute or a ban is lifted, and they are not challenged when
/// they join from now on.
#[tokio::test]
async fn the_join_command_lets_someone_in_past_verification() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    // Approving a join request takes the bot's right to invite.
    api.member(
        BOT,
        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,
            "can_invite_users":true,"user":{"id":BOT}}),
    );
    let keep = auth::Settings {
        enabled: true,
        mode: auth::Mode::Math,
        request_fallback: auth::RequestFallback::Keep,
        ..Default::default()
    };
    e.db.put_settings(&scope, "verification", &keep).await?;
    let changed = |id: i64, by: Value, user: i64, old: &str, new: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"chat_member":{"chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
            "from":by,"date":AT+id,
            "old_chat_member":{"status":old,"user":member(user)},
            "new_chat_member":{"status":new,"user":member(user)}}}))
        .unwrap()
    };
    let request = |id: i64, user: i64| -> Update {
        serde_json::from_value(json!({"update_id":id,"chat_join_request":{
            "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
            "from":member(user),"user_chat_id":user,"date":AT+id}}))
        .unwrap()
    };
    let command =
        |id: i64, from: i64, text: &str| group_message(id, member(from), json!({"text":text}));
    let bot = json!({"id":BOT,"is_bot":true,"first_name":"Bot"});
    let pending = |user: i64| {
        let e = e.clone();
        async move { anyhow::Ok(auth::pending(&e.db, &e.scope(CHAT), user).await?) }
    };
    let state = |user: i64| {
        let e = e.clone();
        async move {
            let state: Option<String> =
                sqlx::query_scalar(&e.db.sql(
                    "SELECT state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?",
                ))
                .bind(&e.tenant)
                .bind(CHAT)
                .bind(user)
                .fetch_optional(&e.db.pool)
                .await?;
            anyhow::Ok(state.unwrap_or_default())
        }
    };
    let decisions = |user: i64| {
        let e = e.clone();
        async move {
            let rows: Vec<(String, i64)> = sqlx::query_as(&e.db.sql(
                "SELECT source,permitted FROM verification_decisions WHERE tenant=? AND chat_id=? AND user_id=? ORDER BY decided_at",
            ))
            .bind(&e.tenant)
            .bind(CHAT)
            .bind(user)
            .fetch_all(&e.db.pool)
            .await?;
            anyhow::Ok(rows)
        }
    };
    let sent = |method: &str, user: i64| -> Vec<Value> {
        api.calls(method)
            .into_iter()
            .filter(|b| b["user_id"] == user)
            .collect()
    };

    // The owner's case. A request that meets no condition is left to the
    // administrators; one approves it in Telegram itself, and the member is
    // challenged on arrival all the same: muted.
    deliver(&e, &request(10, 8201), AT + 10).await?;
    assert!(sent("approveChatJoinRequest", 8201).is_empty());
    deliver(
        &e,
        &changed(11, member(ADMIN), 8201, "left", "member"),
        AT + 11,
    )
    .await?;
    assert!(pending(8201).await?);
    let mutes = sent("restrictChatMember", 8201);
    assert_eq!(mutes.len(), 1, "{mutes:?}");
    assert_eq!(mutes[0]["permissions"], json!({"can_send_messages":false}));
    // Someone who may not operate the bot is told so, and nothing happens.
    let refused = deliver(&e, &command(12, MEMBER, "/入群 8201"), AT + 12).await?;
    assert!(
        said(&refused).contains("你沒有權限使用這個指令"),
        "{refused:?}"
    );
    assert!(pending(8201).await? && !auth::released(&e.db, &scope, 8201).await?);
    // `/入群 <id>` from an administrator on 授權名單: the challenge passes,
    // the group's own permissions are back, and nothing removes them later.
    let done = deliver(&e, &command(13, ADMIN, "/入群 8201"), AT + 13).await?;
    let text = said(&done);
    assert!(
        text.starts_with("✅ 已放行")
            && text.contains("tg://user?id=8201")
            && text.contains("入群驗證直接通過、已解除禁言與限制。之後入群不用驗證。"),
        "{text}"
    );
    assert!(!pending(8201).await?);
    assert_eq!(state(8201).await?, "released");
    let lifted = sent("restrictChatMember", 8201);
    assert_eq!(lifted.len(), 2, "{lifted:?}");
    assert_eq!(lifted[1]["permissions"]["can_send_messages"], true);
    assert!(auth::released(&e.db, &scope, 8201).await?);
    assert_eq!(decisions(8201).await?, [("join_command".to_owned(), 1)]);
    let passed: String = sqlx::query_scalar(&e.db.sql(
        "SELECT body FROM audit_log WHERE tenant=? AND user_id=8201 AND action='verification_passed'",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert!(passed.contains("join_command"), "{passed}");

    // Before anyone approves: `/入群 @username` approves the request itself
    // (the applicant is known by the request), and their arrival is not
    // challenged. Without the right to invite the bot says why instead.
    deliver(&e, &request(20, 8202), AT + 20).await?;
    api.member(8202, json!({"status":"left","user":member(8202)}));
    api.member(
        BOT,
        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":BOT}}),
    );
    let refused = deliver(&e, &command(21, ADMIN, "/入群 @user8202"), AT + 21).await?;
    assert!(
        said(&refused).contains("機器人在目標群組或頻道缺少執行權限"),
        "{refused:?}"
    );
    assert!(!auth::released(&e.db, &scope, 8202).await?);
    api.member(
        BOT,
        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,
            "can_invite_users":true,"user":{"id":BOT}}),
    );
    let done = deliver(&e, &command(22, ADMIN, "/入群 @user8202"), AT + 22).await?;
    assert!(
        said(&done).contains("已批准入群申請。之後入群不用驗證。"),
        "{done:?}"
    );
    assert_eq!(sent("approveChatJoinRequest", 8202).len(), 1);
    deliver(
        &e,
        &changed(23, bot.clone(), 8202, "left", "member"),
        AT + 23,
    )
    .await?;
    assert!(!pending(8202).await?);
    assert!(sent("restrictChatMember", 8202).is_empty());
    assert_eq!(decisions(8202).await?, [("join_command".to_owned(), 1)]);
    // The arrival may come before the bot's approval is confirmed (or an
    // administrator approves in Telegram right after the command): the
    // visit, decided as not passing when the request came, passes.
    deliver(&e, &request(24, 8210), AT + 24).await?;
    api.member(8210, json!({"status":"left","user":member(8210)}));
    e.handle(&command(25, ADMIN, "/入群 8210"), AT + 25).await?;
    deliver(
        &e,
        &changed(26, member(ADMIN), 8210, "left", "member"),
        AT + 26,
    )
    .await?;
    assert!(!pending(8210).await?);
    assert!(sent("restrictChatMember", 8210).is_empty());

    // A request answering its private question (出题验证): the question
    // passes and the request is approved; arriving, they are not muted.
    e.db.put_settings(
        &scope,
        "verification",
        &auth::Settings {
            request_fallback: auth::RequestFallback::Challenge,
            ..keep.clone()
        },
    )
    .await?;
    deliver(&e, &request(30, 8203), AT + 30).await?;
    assert_eq!(state(8203).await?, "pending");
    api.member(8203, json!({"status":"left","user":member(8203)}));
    // The mention as the platform marks it (offsets in UTF-16 units).
    let mention = group_message(
        31,
        member(ADMIN),
        json!({"text":"/入群 @user8203","entities":[{"type":"mention","offset":4,"length":9}]}),
    );
    let done = deliver(&e, &mention, AT + 31).await?;
    assert!(
        said(&done).contains("入群驗證直接通過、已批准入群申請。"),
        "{done:?}"
    );
    assert_eq!(sent("approveChatJoinRequest", 8203).len(), 1);
    deliver(
        &e,
        &changed(32, bot.clone(), 8203, "left", "member"),
        AT + 32,
    )
    .await?;
    assert!(!pending(8203).await?);
    assert!(sent("restrictChatMember", 8203).is_empty());

    // Banned: the ban is lifted (only a ban), and joining again asks nothing.
    api.member(8204, json!({"status":"kicked","user":member(8204)}));
    let done = deliver(&e, &command(40, ADMIN, "/入群 8204"), AT + 40).await?;
    assert!(said(&done).contains("已解除封禁。"), "{done:?}");
    let unbans = sent("unbanChatMember", 8204);
    assert_eq!(unbans.len(), 1, "{unbans:?}");
    assert_eq!(unbans[0]["only_if_banned"], true);
    deliver(
        &e,
        &changed(41, member(8204), 8204, "left", "member"),
        AT + 41,
    )
    .await?;
    assert!(!pending(8204).await?);

    // Muted for something else, named by replying to their message: the
    // group's own permissions are back.
    api.member(
        8205,
        json!({"status":"restricted","is_member":true,"can_send_messages":false,"user":member(8205)}),
    );
    let reply = group_message(
        50,
        member(ADMIN),
        json!({"text":"/入群","reply_to_message":{"message_id":49,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":member(8205),"text":"hi"}}),
    );
    let done = deliver(&e, &reply, AT + 50).await?;
    assert!(said(&done).contains("已解除禁言與限制。"), "{done:?}");
    let lifted = sent("restrictChatMember", 8205);
    assert_eq!(lifted.len(), 1, "{lifted:?}");
    assert_eq!(lifted[0]["permissions"]["can_send_messages"], true);
    let logged: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM moderation_log WHERE tenant=? AND chat_id=? AND target=8205 AND action='unmute' AND actor=?",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(ADMIN)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(logged, 1);

    // In reply to the bot's own notice that names the member (they may have
    // no @username): that member. A notice naming several names nobody.
    deliver(
        &e,
        &changed(55, member(8208), 8208, "left", "member"),
        AT + 55,
    )
    .await?;
    assert!(pending(8208).await?);
    let notice = |id: i64, named: &[i64]| {
        let entities: Vec<Value> = named
            .iter()
            .map(|user| json!({"type":"text_mention","offset":2,"length":3,"user":member(*user)}))
            .collect();
        group_message(
            id,
            member(ADMIN),
            json!({"text":"/入群","reply_to_message":{"message_id":500,"date":AT,
                "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
                "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},
                "text":"🛡 Mem，請到私聊完成驗證。","entities":entities}}),
        )
    };
    let several = deliver(&e, &notice(56, &[8208, 8209]), AT + 56).await?;
    assert!(said(&several).contains("用法：/入群"), "{several:?}");
    assert!(pending(8208).await?);
    let done = deliver(&e, &notice(57, &[8208]), AT + 57).await?;
    assert!(
        said(&done).contains("tg://user?id=8208") && said(&done).contains("入群驗證直接通過"),
        "{done:?}"
    );
    assert!(!pending(8208).await?);
    // A question in the group sent before 10-04 names nobody (群內作答; one
    // sent since mentions its member too), but its answer buttons carry
    // the member; another group's would name nobody here.
    deliver(
        &e,
        &changed(58, member(8211), 8211, "left", "member"),
        AT + 58,
    )
    .await?;
    let question = |id: i64, chat: i64| {
        group_message(
            id,
            member(ADMIN),
            json!({"text":"/入群","reply_to_message":{"message_id":501,"date":AT,
                "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},
                "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"請完成驗證：37 + 5 = ?",
                "reply_markup":{"inline_keyboard":[[
                    {"text":"42","callback_data":format!("v:{chat}:8211:abc123:0")},
                    {"text":"43","callback_data":format!("v:{chat}:8211:abc123:1")}]]}}}),
        )
    };
    let elsewhere = deliver(&e, &question(59, CHAT - 1), AT + 59).await?;
    assert!(said(&elsewhere).contains("用法：/入群"), "{elsewhere:?}");
    assert!(pending(8211).await?);
    let done = deliver(&e, &question(62, CHAT), AT + 62).await?;
    assert!(said(&done).contains("tg://user?id=8211"), "{done:?}");
    assert!(!pending(8211).await?);

    // Nobody the bot has seen, and no one named: said, nothing done.
    let unknown = deliver(&e, &command(60, ADMIN, "/入群 @nobody123"), AT + 60).await?;
    assert!(said(&unknown).contains("找不到 @nobody123"), "{unknown:?}");
    let usage = deliver(&e, &command(61, ADMIN, "/入群"), AT + 61).await?;
    assert!(said(&usage).contains("用法：/入群"), "{usage:?}");

    // On the blacklist: they would be banned at the door, so not let in.
    sqlx::query(&e.db.sql(
        "INSERT INTO blacklist(scope,user_id,reason,added_by,created_at) VALUES (?,8206,'test',1,?)",
    ))
    .bind(&e.tenant)
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    let listed = deliver(&e, &command(70, ADMIN, "/入群 8206"), AT + 70).await?;
    assert!(said(&listed).contains("在黑名單裡"), "{listed:?}");
    assert!(!auth::released(&e.db, &scope, 8206).await?);

    // 「管理员手动解除者免验证」 off: the challenge under way still passes,
    // the notice says the next arrival is asked again, and it is.
    e.db.put_settings(
        &scope,
        "verification",
        &auth::Settings {
            manual_release: false,
            ..keep
        },
    )
    .await?;
    deliver(
        &e,
        &changed(80, member(8207), 8207, "left", "member"),
        AT + 80,
    )
    .await?;
    assert!(pending(8207).await?);
    let done = deliver(&e, &command(81, ADMIN, "/入群 8207"), AT + 81).await?;
    let text = said(&done);
    assert!(
        text.contains("入群驗證直接通過") && text.contains("已關閉，他之後再入群仍要驗證"),
        "{text}"
    );
    assert!(!pending(8207).await?);
    deliver(
        &e,
        &changed(82, member(8207), 8207, "member", "left"),
        AT + 82,
    )
    .await?;
    deliver(
        &e,
        &changed(83, member(8207), 8207, "left", "member"),
        AT + 83,
    )
    .await?;
    assert!(pending(8207).await?);

    // No timeout of the challenges that passed removes anyone later.
    run_jobs(&e, AT + 1000).await?;
    for user in [8201, 8202, 8203, 8204, 8205] {
        assert!(sent("banChatMember", user).is_empty(), "{user}");
        assert!(sent("declineChatJoinRequest", user).is_empty(), "{user}");
    }
    Ok(())
}

#[tokio::test]
async fn webapp_mode_is_refused_and_falls_back_without_a_public_address() -> Result<()> {
    assert!(webapp::global().is_none() && !webapp::available());
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    // The owner reads Simplified Chinese.
    let owner: User = serde_json::from_value(json!({"id":OWNER,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    let click = |id: i64, data: String| -> Update {
        serde_json::from_value(
            json!({"update_id":id,"callback_query":{"id":format!("c{id}"),
            "from":{"id":OWNER,"first_name":"O"},"data":data,
            "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
            "from":{"id":BOT,"is_bot":true},"text":"menu"}}}),
        )
        .unwrap()
    };
    let buttons = |effect: &Effect| -> Vec<Value> {
        effect.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|row| row.as_array().cloned().unwrap_or_default())
            .collect()
    };
    let page = |id: i64| {
        let e = e.clone();
        let update = click(id, format!("m:{CHAT}:verification"));
        async move {
            let effects = e.handle(&update, AT).await?;
            anyhow::Ok(
                effects
                    .into_iter()
                    .find(|x| x.body["text"].is_string())
                    .unwrap(),
            )
        }
    };
    let choose = format!("s:{CHAT}:verification:mode:webapp");
    let shown = page(1).await?;
    let locked: Vec<Value> = buttons(&shown)
        .into_iter()
        .filter(|b| b["callback_data"] == choose)
        .collect();
    assert_eq!(locked.len(), 1);
    assert_eq!(locked[0]["text"], "🔒 WebApp");
    // Chosen: refused with the reason; the stored mode stays.
    let refused = match e.handle(&click(2, choose.clone()), AT).await {
        Ok(effects) => texts(&effects),
        Err(error) => gouer::bot::editor::error_text(&error, "zh-CN").unwrap_or_default(),
    };
    assert!(
        refused
            .contains("WebApp 验证尚未设置：请部署者设置 WEBAPP_URL 与 WEBAPP_BIND 后重新启动。"),
        "{refused}"
    );
    assert_eq!(
        settings::current(&e.db, &scope, "verification").await?["mode"],
        "button"
    );
    // Had all the same: the page warns, and a newcomer gets a sum, answered
    // in private as the group chose.
    e.db.put_settings(
        &scope,
        "verification",
        &json!({"enabled":true,"mode":"webapp","place":"private","timeout_seconds":120}),
    )
    .await?;
    let shown = page(3).await?;
    let text = shown.body["text"].as_str().unwrap();
    assert!(
        text.contains("模式: WebApp（私聊作答）")
            && text.contains("⚠️ WebApp 模式需要部署者设置公开网址，目前改用数学题。"),
        "{text}"
    );
    assert!(buttons(&shown).iter().any(|b| b["text"] == "✅ 🔒 WebApp"));
    let newcomer = json!({"id":MEMBER,"first_name":"New","username":"newcomer"});
    let joined: Update = serde_json::from_value(json!({"update_id":4,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":newcomer.clone(),"date":AT,
        "old_chat_member":{"status":"left","user":newcomer.clone()},
        "new_chat_member":{"status":"member","user":newcomer}}}))?;
    e.handle(&joined, AT).await?;
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    let c: auth::Challenge = serde_json::from_str(&body)?;
    assert_eq!((c.mode, c.destination), (auth::Mode::Math, MEMBER));
    assert_eq!(c.options.len(), 4);
    let started = queued(&e, &format!("{}:verify-start:{CHAT}:{MEMBER}", e.tenant)).await?;
    assert_eq!(
        started[1].body["reply_markup"]["inline_keyboard"][0][0]["url"],
        format!("https://t.me/test_bot?start=v_{CHAT}_{}", c.nonce)
    );
    let recorded: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM audit_log WHERE tenant=? AND action='verification_mode_fallback'",
        ))
        .bind(&e.tenant)
        .fetch_all(&e.db.pool)
        .await?;
    assert_eq!(recorded.len(), 1);
    let recorded: Value = serde_json::from_str(&recorded[0])?;
    assert_eq!(
        (
            &recorded["from"],
            &recorded["to"],
            &recorded["place"],
            &recorded["reason"]
        ),
        (
            &json!("webapp"),
            &json!("math"),
            &json!("private"),
            &json!("webapp_unavailable")
        )
    );
    // A group from before 驗證位置 (群内 stored under it, 審查 09-29): its
    // page says 私聊作答 with the warning, and the sum is indeed asked in
    // private.
    e.db.put_settings(
        &scope,
        "verification",
        &json!({"enabled":true,"mode":"webapp","timeout_seconds":120}),
    )
    .await?;
    let shown = page(5).await?;
    let text = shown.body["text"].as_str().unwrap();
    assert!(
        text.contains("模式: WebApp（私聊作答）")
            && text.contains("⚠️ WebApp 模式需要部署者设置公开网址，目前改用数学题。"),
        "{text}"
    );
    let older = json!({"id":MEMBER + 1,"first_name":"Old","username":"older"});
    let joined: Update = serde_json::from_value(json!({"update_id":6,"chat_member":{
        "chat":{"id":CHAT,"type":"supergroup","title":"Matrix"},"from":older.clone(),"date":AT,
        "old_chat_member":{"status":"left","user":older.clone()},
        "new_chat_member":{"status":"member","user":older}}}))?;
    e.handle(&joined, AT).await?;
    let body: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER + 1)
    .fetch_one(&e.db.pool)
    .await?;
    let old: auth::Challenge = serde_json::from_str(&body)?;
    assert_eq!((old.mode, old.destination), (auth::Mode::Math, MEMBER + 1));
    // The same for a join request, and for a group whose 驗證位置 says 群内
    // (the sum is still asked in private, as its page says, unless the
    // private chat cannot be reached); with the page served, WebApp itself.
    let settings = auth::Settings {
        enabled: true,
        mode: auth::Mode::WebApp,
        ..Default::default()
    };
    let info = |webapp: bool| auth::StartInfo {
        username: "test_bot".into(),
        webapp,
        ..Default::default()
    };
    let plan = auth::plan(&settings, true, &info(false));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, true, Some("webapp_unavailable"))
    );
    let grouped = auth::Settings {
        place: auth::Place::Group,
        ..settings.clone()
    };
    let plan = auth::plan(&grouped, false, &info(false));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, true, Some("webapp_unavailable"))
    );
    let nameless = auth::StartInfo {
        username: String::new(),
        ..info(false)
    };
    let plan = auth::plan(&grouped, false, &nameless);
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::Math, false, Some("webapp_unavailable"))
    );
    let plan = auth::plan(&grouped, false, &info(true));
    assert_eq!(
        (plan.mode, plan.private, plan.fallback),
        (auth::Mode::WebApp, true, None)
    );
    // A WebApp challenge made before the page went away says so in private
    // rather than showing a button that leads nowhere.
    let orphan = auth::Challenge {
        mode: auth::Mode::WebApp,
        options: vec![],
        ..c
    };
    let told = auth::private_content(CHAT, &orphan, "Matrix", "zh-CN", AT)?;
    assert_eq!(told.method, "sendMessage");
    assert!(
        told.body["text"]
            .as_str()
            .unwrap()
            .contains("WebApp 验证页暂时无法使用"),
        "{told:?}"
    );
    assert!(!told.body.to_string().contains("web_app"));
    assert!(
        api.calls("sendMessage")
            .iter()
            .all(|b| !b.to_string().contains("web_app"))
    );
    Ok(())
}

/// 刷屏 (09-30, the user: 「整波都刪」): once a member's wave floods, all of
/// it goes, its first messages too, and each message while the wave goes on
/// (under ten seconds apart), even slower; a longer pause starts a new wave.
#[tokio::test]
async fn a_flood_takes_its_whole_wave_and_what_follows() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            flood_limit: 3,
            flood_window: 10,
            penalty: Penalty::Delete,
            ..Default::default()
        },
    )
    .await?;
    let sent = |id: i64, seconds: i64| {
        let mut update = group_message(id, member(43), json!({}));
        update.message.as_mut().unwrap().date = AT + seconds;
        update
    };
    for (id, seconds) in [(400, 0), (401, 1), (402, 2)] {
        let quiet = e.handle(&sent(id, seconds), AT + seconds).await?;
        assert!(!spam_deleted(&quiet, "spam"), "{id} within the limit");
    }
    let flood = e.handle(&sent(403, 3), AT + 3).await?;
    assert!(spam_deleted(&flood, "spam"));
    let wave: Vec<i64> = flood
        .iter()
        .filter(|x| x.method == "deleteMessages")
        .flat_map(|x| {
            x.body["message_ids"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_i64())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(wave, [400, 401, 402]);
    // Slower now, but nine seconds after the last: the wave goes on.
    assert!(spam_deleted(
        &e.handle(&sent(404, 12), AT + 12).await?,
        "spam"
    ));
    // Eighteen seconds of quiet: a new wave, left alone.
    assert!(!spam_deleted(
        &e.handle(&sent(405, 30), AT + 30).await?,
        "spam"
    ));
    Ok(())
}

/// 相簿只算一則 (1.1 補六十二, 10-28; on the owner's host one album of six
/// flooded 示範群G's limit of five and took the member's words along): an
/// album counts once, and is warned for once, though each of its pictures
/// still goes with a flooding wave.
#[tokio::test]
async fn an_album_counts_once_and_is_warned_for_once() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            flood_limit: 5,
            flood_window: 10,
            penalty: Penalty::Warn,
            warn_limit: 5,
            ..Default::default()
        },
    )
    .await?;
    let sent = |id: i64, seconds: i64, album: Option<&str>| {
        let extra = match album {
            Some(album) => {
                json!({"photo":[{"file_id":format!("f{id}"),"file_unique_id":format!("u{id}")}],
                "media_group_id":album,"text":null})
            }
            None => json!({}),
        };
        let mut update = group_message(id, member(43), extra);
        update.message.as_mut().unwrap().date = AT + seconds;
        update
    };
    // An album of ten pictures: one post, left alone.
    for id in 500..510 {
        let quiet = e
            .handle(&sent(id, (id - 500) / 5, Some("A1")), AT + 1)
            .await?;
        assert!(!spam_deleted(&quiet, "spam"), "picture {id}");
    }
    // Four words after it: five posts, still under the limit.
    for id in 510..514 {
        let quiet = e.handle(&sent(id, id - 508, None), AT + 6).await?;
        assert!(!spam_deleted(&quiet, "spam"), "words {id}");
    }
    // The fifth: six posts in ten seconds, the whole wave goes.
    let flood = e.handle(&sent(514, 7, None), AT + 7).await?;
    assert!(spam_deleted(&flood, "spam"));
    let wave: Vec<i64> = flood
        .iter()
        .filter(|x| x.method == "deleteMessages")
        .flat_map(|x| x.body["message_ids"].as_array().unwrap().clone())
        .filter_map(|v| v.as_i64())
        .collect();
    assert_eq!(wave, (500..514).collect::<Vec<_>>());
    let scope = e.scope(CHAT);
    let warnings = |at| gouer::moderation::warnings::count_at(&e, &scope, 43, at);
    assert_eq!(warnings(AT + 7).await?, 1);
    // Another album while the wave goes on: each picture goes, one warning.
    for id in 515..519 {
        let gone = e.handle(&sent(id, 8, Some("A2")), AT + 8).await?;
        assert!(spam_deleted(&gone, "spam"), "picture {id}");
        assert!(
            gone.iter().all(|x| x.method != "restrictChatMember"),
            "picture {id}"
        );
    }
    assert_eq!(warnings(AT + 8).await?, 2);
    Ok(())
}

/// An edit sends nothing new (1.1 補六十二, 10-28: a member tag given handed
/// 25 of a member's messages over again, each taking her wave once more):
/// no edit, the member's or one Telegram makes up, sets a flood off.
#[tokio::test]
async fn edits_set_no_flood_off() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            flood_limit: 3,
            flood_window: 10,
            penalty: Penalty::Delete,
            ..Default::default()
        },
    )
    .await?;
    let sent = |id: i64, seconds: i64| {
        let mut update = group_message(id, member(43), json!({}));
        update.message.as_mut().unwrap().date = AT + seconds;
        update
    };
    let edited = |id: i64, seconds: i64, text: &str, tag: bool| {
        let mut update = sent(id, 0);
        update.update_id = 10_000 + id * 10 + seconds;
        let mut message = update.message.take().unwrap();
        message.text = Some(text.into());
        message.edit_date = Some(AT + seconds);
        if tag {
            message.extra.insert("sender_tag".into(), json!("龟龟"));
        }
        update.edited_message = Some(message);
        update
    };
    for (id, seconds) in [(400, 0), (401, 1), (402, 2)] {
        e.handle(&sent(id, seconds), AT + seconds).await?;
    }
    assert!(spam_deleted(
        &e.handle(&sent(403, 3), AT + 3).await?,
        "spam"
    ));
    // While the wave would still go on: a member tag given, and a real edit.
    for update in [
        edited(400, 5, "hello there", true),
        edited(401, 6, "hello again", false),
    ] {
        let effects = e.handle(&update, AT + 6).await?;
        assert!(!spam_deleted(&effects, "spam"), "{effects:?}");
        assert!(effects.iter().all(|x| x.method != "deleteMessages"));
    }
    // Nor do edits count toward a new wave: three messages, edited over and
    // over, stay under a limit of three.
    for (id, seconds) in [(410, 40), (411, 41), (412, 42)] {
        e.handle(&sent(id, seconds), AT + seconds).await?;
        for again in 0..3 {
            let effects = e
                .handle(
                    &edited(id, seconds + again, &format!("v{again}"), false),
                    AT + seconds,
                )
                .await?;
            assert!(!spam_deleted(&effects, "spam"));
        }
    }
    Ok(())
}

#[test]
fn a_wave_floods_when_any_window_holds_too_many() {
    use gouer::moderation::rules::flood_wave;
    // Messages of no album, as (message_id, sent_at, album).
    let loose = |times: &[(i64, i64)]| -> Vec<(i64, i64, String)> {
        times
            .iter()
            .map(|(id, at)| (*id, *at, String::new()))
            .collect()
    };
    // Ten messages over eighteen seconds, never more than a second or six
    // apart: one wave; five of them within ten seconds floods a limit of 5.
    let sent: Vec<(i64, i64)> = [0, 3, 5, 6, 8, 14, 15, 16, 17, 18]
        .iter()
        .enumerate()
        .map(|(i, s)| (i as i64 + 1, *s))
        .collect();
    assert_eq!(flood_wave(&loose(&sent), 10, 5), Some((1..=10).collect()));
    // Every message 5 seconds apart: one long wave, never 6 in 10 seconds.
    let steady: Vec<(i64, i64)> = (0..20).map(|i| (i + 1, i * 5)).collect();
    assert_eq!(flood_wave(&loose(&steady), 10, 5), None);
    // The wave starts after the last pause longer than the window.
    let paused = [
        (1, 0),
        (2, 1),
        (3, 2),
        (4, 3),
        (5, 20),
        (6, 21),
        (7, 22),
        (8, 23),
    ];
    assert_eq!(flood_wave(&loose(&paused), 10, 3), Some(vec![5, 6, 7, 8]));
    assert_eq!(flood_wave(&[], 10, 3), None);
}

/// 相簿只算一則 (1.1 補六十二, 10-28): Telegram hands an album over one
/// message a picture; 刷屏 counts it once, and takes all of it when it is
/// part of a flood.
#[test]
fn an_album_is_one_post_of_a_wave() {
    use gouer::moderation::rules::flood_wave;
    let post = |id: i64, at: i64, album: &str| (id, at, album.to_owned());
    // Ten pictures of one album over two seconds: one post, no flood.
    let album: Vec<_> = (1..=10).map(|i| post(i, i / 5, "A")).collect();
    assert_eq!(flood_wave(&album, 10, 5), None);
    // The same ten pictures sent one by one: ten posts, a flood as before.
    let loose: Vec<_> = (1..=10).map(|i| post(i, i / 5, "")).collect();
    assert_eq!(flood_wave(&loose, 10, 5), Some((1..=10).collect()));
    // Five words, then an album: six posts in ten seconds; the album goes
    // with the words.
    let mut mixed: Vec<_> = (1..=5).map(|i| post(i, i, "")).collect();
    mixed.extend((6..=9).map(|i| post(i, 6, "B")));
    assert_eq!(flood_wave(&mixed, 10, 5), Some((1..=9).collect()));
    // Two albums and three words: five posts, under the limit.
    let mut two: Vec<_> = (1..=4).map(|i| post(i, 0, "C")).collect();
    two.extend((5..=7).map(|i| post(i, i, "")));
    two.extend((8..=12).map(|i| post(i, 8, "D")));
    assert_eq!(flood_wave(&two, 10, 5), None);
}
