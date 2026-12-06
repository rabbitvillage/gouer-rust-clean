//! 色情檢測 (09-28, 整合計畫步驟 12): the owners' AI looks at the pictures,
//! stickers and video covers members post, in the background, and a score
//! from the group's threshold removes the message and punishes (by default
//! delete and mute for 365 days, 09-28 使用者逐項核對). Off by default and
//! only on the owners' AI vision; administrators, the whitelist and the
//! linked channel's forwards are looked at too and only removed (09-30); a
//! failed look is tried again, three tries, then passes; verdicts are kept
//! per picture; the queue bounds the cost (no daily limit since 09-30); an
//! administrator's 「测图」 only reports, with why a look failed; the page
//! in three languages. The vision model and the platform are stand-ins.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        groupcmds, settings,
    },
    db::Database,
    model::{Effect, Update},
    moderation::{
        ai::{self, AiError, Models, Rating, Service, ServiceConfig},
        nsfw::{self, Settings, Usage},
        rules::Penalty,
        warnings,
    },
    runtime,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const MEMBER: i64 = 42;
const FRIEND: i64 = 43;
const BOT: i64 = 99;
/// The deployment's ENCRYPTION_KEY in these tests.
const SECRET: [u8; 32] = [7; 32];
const DAY: i64 = 86_400;
/// OWNER is the bot's owner; group notices are in Simplified Chinese and the
/// host's day is Shanghai's, as in production.
fn environment() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe {
        std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string());
        std::env::set_var("GOUER_DEFAULT_LANGUAGE", "zh-CN");
        std::env::set_var("GOUER_DEFAULT_TIMEZONE", "Asia/Shanghai");
    });
}
/// The pages count today's pictures by the clock, so the tests run on it.
fn now() -> i64 {
    gouer::db::now()
}

/// A small real PNG followed by `tail` (a decoder stops at its end, the
/// stand-in model reads the tail).
fn png(tail: &[u8]) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 200, 200]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    let mut bytes = out.into_inner();
    bytes.extend_from_slice(tail);
    bytes
}
fn webp(tail: &[u8]) -> Vec<u8> {
    let mut bytes = b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec();
    bytes.extend_from_slice(tail);
    bytes
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    downloads: Mutex<Vec<String>>,
    /// getChat's type; a supergroup unless set.
    kind: Mutex<String>,
}
impl Api {
    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn downloads(&self) -> Vec<String> {
        self.downloads.lock().unwrap().clone()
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
            "getChatMember" => match body["user_id"].as_i64().unwrap_or(0) {
                OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                id @ (ADMIN | BOT) => json!({"status":"administrator","user":{"id":id},
                    "can_delete_messages":true,"can_restrict_members":true}),
                id => json!({"status":"member","user":{"id":id}}),
            },
            "getChat" => {
                let kind = self.kind.lock().unwrap().clone();
                let kind = if kind.is_empty() {
                    "supergroup".into()
                } else {
                    kind
                };
                json!({"id":body["chat_id"],"type":kind,"title":"测试群","permissions":{"can_send_messages":true}})
            }
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            "sendMessage" => json!({"message_id":50,"date":now()}),
            _ => json!(true),
        })
    }
    /// A picture whose tail is its file id: "big" is over 5 MB, "junk" is no
    /// picture, "webp" a WebP; the rest are PNG.
    async fn download(&self, file_id: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        self.downloads.lock().unwrap().push(file_id.into());
        Ok(if file_id.contains("big") {
            vec![0; 6 * 1024 * 1024]
        } else if file_id.contains("junk") {
            b"not a picture".to_vec()
        } else if file_id.contains("webp") {
            webp(file_id.as_bytes())
        } else {
            png(file_id.as_bytes())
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

/// The vision model: 95 for a picture whose bytes say "porn", 5 otherwise;
/// silent (no usable answer) when told so, failing with `why` when set, and
/// failing (busy) the next `failing` times.
#[derive(Default)]
struct Eyes {
    asked: Mutex<Vec<String>>,
    silent: Mutex<bool>,
    why: Mutex<Option<AiError>>,
    failing: Mutex<usize>,
}
impl Eyes {
    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}
#[async_trait]
impl Models for Eyes {
    fn screen_model(&self) -> String {
        "jev-1.13".into()
    }
    fn review_models(&self) -> Vec<String> {
        vec![]
    }
    async fn screen(&self, _: &str) -> Option<f64> {
        None
    }
    async fn review(&self, _: &str, _: &str) -> Option<(bool, i64, String)> {
        None
    }
    fn vision_model(&self) -> String {
        "fake-vision".into()
    }
    async fn rate_image_why(&self, image: &[u8], mime: &str) -> Result<Rating, AiError> {
        if let Some(why) = *self.why.lock().unwrap() {
            self.asked.lock().unwrap().push(mime.into());
            return Err(why);
        }
        {
            let mut failing = self.failing.lock().unwrap();
            if *failing > 0 {
                *failing -= 1;
                self.asked.lock().unwrap().push(mime.into());
                return Err(AiError::Busy);
            }
        }
        self.rate_image(image, mime).await.ok_or(AiError::Empty)
    }
    async fn rate_image(&self, image: &[u8], mime: &str) -> Option<Rating> {
        self.asked.lock().unwrap().push(mime.into());
        if *self.silent.lock().unwrap() {
            return None;
        }
        let explicit = image.windows(4).any(|w| w == b"porn");
        Some(Rating {
            score: if explicit { 95 } else { 5 },
            label: if explicit { "porn" } else { "neutral" }.into(),
            reason: "测试".into(),
        })
    }
}

async fn setup() -> Result<(Engine, Arc<Api>, Arc<Eyes>)> {
    environment();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let eyes = Arc::new(Eyes::default());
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
        ai: Arc::new(Service::with_models(
            SECRET,
            eyes.clone() as Arc<dyn Models>,
        )),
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
    Ok((e, api, eyes))
}
/// The owners' AI service, filled in and switched on, with `config`'s
/// models and limits.
async fn owners_ai(e: &Engine, config: ServiceConfig) -> Result<()> {
    let config = ServiceConfig {
        enabled: true,
        key: e.ai.seal(&e.tenant, "sk-test-key-0000")?,
        key_hint: "0000".into(),
        ..config
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await
}
fn vision(limit: i64) -> ServiceConfig {
    ServiceConfig {
        vision_model: "qwen-vl-max".into(),
        vision_daily_limit: limit,
        ..Default::default()
    }
}
/// The group's check on, as `settings` has it otherwise.
async fn switch_on(e: &Engine, settings: Settings) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        nsfw::MODULE,
        &Settings {
            enabled: true,
            ..settings
        },
    )
    .await
}
/// The settings these tests were written for: a mute at once (the default
/// until 10-03, when it became a warning with the mute at the third).
fn muting() -> Settings {
    Settings {
        penalty: Penalty::Mute,
        ..Settings::default()
    }
}
async fn ready(e: &Engine, settings: Settings) -> Result<()> {
    owners_ai(e, vision(1000)).await?;
    switch_on(e, settings).await
}

fn message(id: i64, from: i64, at: i64, extra: Value) -> Value {
    let mut message = json!({"message_id":id,"date":at,"chat":{"id":CHAT,"type":"supergroup","title":"测试群"},"from":{"id":from,"first_name":"Mem"}});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    message
}
fn post(id: i64, from: i64, at: i64, extra: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":message(id, from, at, extra)})).unwrap()
}
/// Message `id` edited (update `update`).
fn edit(update: i64, id: i64, from: i64, at: i64, extra: Value) -> Update {
    let mut message = message(id, from, at, extra);
    message["edit_date"] = json!(at + 1);
    serde_json::from_value(json!({"update_id":update,"edited_message":message})).unwrap()
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":now(),"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"O"},"text":text}})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":now(),"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// A photo in a thumbnail and a medium size (the latter is looked at).
fn photo(file: &str, unique: &str) -> Value {
    json!({"photo":[
        {"file_id":format!("{file}-thumb"),"file_unique_id":format!("{unique}-thumb"),"width":90,"height":67,"file_size":1200},
        {"file_id":file,"file_unique_id":unique,"width":800,"height":600,"file_size":40000}
    ]})
}
fn thumb(file: &str, unique: &str) -> Value {
    json!({"file_id":file,"file_unique_id":unique,"width":320,"height":180,"file_size":9000})
}

/// The queued looks: (id, state).
async fn looks(e: &Engine) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT id,state FROM jobs WHERE tenant=? AND kind='nsfw_check' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}
/// Run every due job at `at`; the effects the looks that were waiting queued.
async fn run(e: &Engine, at: i64) -> Result<Vec<Effect>> {
    let waiting: Vec<String> = looks(e)
        .await?
        .into_iter()
        .filter(|(_, state)| state == "pending")
        .map(|(id, _)| id)
        .collect();
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        runtime::execute_job_at(e, &job, at).await?;
    }
    let mut effects = vec![];
    for id in waiting {
        let bodies: Vec<String> = sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{id}:%"))
        .fetch_all(&e.db.pool)
        .await?;
        for body in bodies {
            effects.push(serde_json::from_str(&body)?);
        }
    }
    Ok(effects)
}
fn methods(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|e| e.method.as_str()).collect()
}
fn texts(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|")
}
async fn usage(e: &Engine, at: i64) -> Result<Usage> {
    nsfw::usage_today(&e.db, &e.scope(CHAT), at).await
}
async fn stored(e: &Engine) -> Result<Settings> {
    e.db.settings(&e.scope(CHAT), nsfw::MODULE).await
}
/// The page among the effects, or the one edited in place.
fn page(effects: &[Effect], api: &Api) -> Value {
    if let Some(page) = effects
        .iter()
        .rev()
        .find(|e| e.body.get("reply_markup").is_some())
    {
        return page.body.clone();
    }
    api.calls()
        .into_iter()
        .rev()
        .find(|(m, b)| m == "editMessageText" && b.get("reply_markup").is_some())
        .map(|(_, b)| b)
        .expect("a page")
}
fn callbacks(page: &Value) -> Vec<Vec<String>> {
    page["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn nsfw_cannot_be_switched_on_without_the_ai_service() -> Result<()> {
    let (e, api, _) = setup().await?;
    assert!(!Settings::default().enabled);
    assert!(runtime::off_lane(nsfw::KIND));
    // A look's waits end well within a job's time limit, leaving the rest
    // time for the database (a job cut short would look again and pay twice).
    assert!(
        nsfw::LONGEST_WAIT + std::time::Duration::from_secs(10)
            <= runtime::Pace::default().job_timeout
    );
    let on = format!("s:{CHAT}:nsfw:enabled:true");
    let refusal = "色情检测需要 AI 看图：请业主先在私聊发 /ai 填入 API、设置看图模型并开启总开关。";
    // Nothing filled in: shown on, then restored with why.
    let effects = e.handle(&click(1, OWNER, &on), now()).await?;
    assert!(texts(&effects).contains(refusal), "{effects:?}");
    assert!(!stored(&e).await?.enabled);
    let shown = page(&effects, &api);
    let text = shown["text"].as_str().unwrap();
    assert!(
        text.contains("/ai") && text.contains("尚未填入 API"),
        "{text}"
    );
    // Filled in and switched on, but no vision model (the default, 09-28), or
    // a vision limit of 0: still refused.
    for (id, config) in [(2, ServiceConfig::default()), (3, vision(0))] {
        owners_ai(&e, config).await?;
        let effects = e.handle(&click(id, OWNER, &on), now()).await?;
        assert!(texts(&effects).contains(refusal), "{effects:?}");
        assert!(!stored(&e).await?.enabled);
    }
    // A vision model: it switches on, and the page names the model.
    owners_ai(&e, vision(1000)).await?;
    e.handle(&click(4, OWNER, &on), now()).await?;
    assert!(stored(&e).await?.enabled);
    let shown = page(
        &e.handle(&click(5, OWNER, &format!("m:{CHAT}:nsfw")), now())
            .await?,
        &api,
    );
    let text = shown["text"].as_str().unwrap();
    assert!(
        text.contains("qwen-vl-max") && !text.contains("/ai"),
        "{text}"
    );
    // An import brings the switch only over a service that can look, and
    // needs the rights the page asks (a mute by default).
    let body = json!({"enabled":true});
    let looking = ServiceConfig {
        enabled: true,
        key: "sealed".into(),
        ..vision(1000)
    };
    assert_eq!(
        groupcmds::imported("nsfw", &body, None, &looking)?["enabled"],
        true
    );
    let blind = ServiceConfig {
        vision_model: String::new(),
        ..looking.clone()
    };
    let spent = ServiceConfig {
        vision_daily_limit: 0,
        ..looking.clone()
    };
    for service in [blind, spent] {
        assert_eq!(
            groupcmds::imported("nsfw", &body, None, &service)?["enabled"],
            false
        );
    }
    assert!(groupcmds::needs_delete("nsfw", &body));
    assert!(!groupcmds::needs_delete("nsfw", &json!({"enabled":false})));
    Ok(())
}

#[tokio::test]
async fn pictures_are_queued_judged_and_blocked() -> Result<()> {
    let (e, api, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    // The message stays meanwhile; one look is queued.
    let effects = e
        .handle(&post(1, MEMBER, at, photo("porn-1", "u-porn")), at)
        .await?;
    assert!(!methods(&effects).contains(&"deleteMessage"), "{effects:?}");
    let queued = looks(&e).await?;
    assert_eq!(queued.len(), 1);
    assert!(queued[0].0.len() <= 128 - 5);
    // Judged: deleted, muted for 365 days (the default) and announced.
    let effects = run(&e, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert_eq!(
        effects[0].body["_automatic_moderation"]["module"],
        nsfw::MODULE
    );
    assert_eq!(effects[1].body["until_date"], at + 365 * DAY);
    let notice = effects[2].body["text"].as_str().unwrap();
    assert!(
        notice.contains("🔞") && notice.contains("95%") && notice.contains("禁言 365 天"),
        "{notice}"
    );
    assert!(notice.contains("tg://user?id=42"), "{notice}");
    assert_eq!(effects[2].body["_after_send"]["delete_after"], 10);
    // The send-time checks passed: the platform got the removal and the mute.
    let calls = api.calls();
    assert!(
        calls
            .iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 1)
    );
    assert!(
        calls
            .iter()
            .any(|(m, b)| m == "restrictChatMember" && b["user_id"] == MEMBER)
    );
    // The mute is on the moderation log as the check's, for its length (09-28).
    let logged: Vec<(i64, i64, String, String)> =
        sqlx::query_as(&e.db.sql(
            "SELECT actor,target,action,detail FROM moderation_log WHERE tenant=? AND chat_id=?",
        ))
        .bind(&e.tenant)
        .bind(CHAT)
        .fetch_all(&e.db.pool)
        .await?;
    assert_eq!(logged.len(), 1);
    let (actor, target, action, detail) = &logged[0];
    assert_eq!((*actor, *target, action.as_str()), (0, MEMBER, "mute"));
    assert_eq!(
        serde_json::from_str::<Value>(detail)?,
        json!({"seconds":365 * DAY,"source":nsfw::MODULE})
    );
    // The medium size was fetched, as a PNG, and asked about once.
    assert_eq!(api.downloads(), ["porn-1"]);
    assert_eq!(*eyes.asked.lock().unwrap(), ["image/png"]);
    let audits: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='nsfw_blocked'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audits, 1);
    assert_eq!(
        usage(&e, at).await?,
        Usage {
            checks: 1,
            blocked: 1,
            skipped: 0,
            failed: 0
        }
    );
    assert_eq!(looks(&e).await?[0].1, "done");
    Ok(())
}

#[tokio::test]
async fn safe_pictures_pass_and_verdicts_are_cached_by_unique_id() -> Result<()> {
    let (e, _, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    e.handle(&post(1, MEMBER, at, photo("safe-1", "u-safe")), at)
        .await?;
    assert!(run(&e, at).await?.is_empty());
    assert_eq!(eyes.asked(), 1);
    let kept = nsfw::cached(&e.db, &e.tenant, "u-safe", at).await?.unwrap();
    assert_eq!((kept.score, kept.model.as_str()), (5, "fake-vision"));
    // The same picture again (another file id, the same unique id): nothing
    // queued, nothing asked.
    let effects = e
        .handle(&post(2, FRIEND, at, photo("safe-2", "u-safe")), at)
        .await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(looks(&e).await?.len(), 1);
    // An explicit picture, judged once; then posted by someone else, it is
    // removed at once, without a look.
    e.handle(&post(3, MEMBER, at, photo("porn-1", "u-porn")), at)
        .await?;
    run(&e, at).await?;
    assert_eq!(eyes.asked(), 2);
    let effects = e
        .handle(&post(4, FRIEND, at, photo("porn-2", "u-porn")), at)
        .await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert_eq!(effects[0].body["message_id"], 4);
    assert_eq!(effects[1].body["user_id"], FRIEND);
    assert_eq!(looks(&e).await?.len(), 2);
    assert_eq!(eyes.asked(), 2);
    let audit: String =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM audit_log WHERE tenant=? AND action='nsfw_blocked' AND user_id=?",
        ))
        .bind(&e.tenant)
        .bind(FRIEND)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(serde_json::from_str::<Value>(&audit)?["cached"], true);
    // Past 30 days a verdict is looked at again.
    let later = at + 31 * DAY;
    assert!(
        nsfw::cached(&e.db, &e.tenant, "u-safe", later)
            .await?
            .is_none()
    );
    e.handle(&post(5, FRIEND, later, photo("safe-3", "u-safe")), later)
        .await?;
    assert_eq!(looks(&e).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn stickers_videos_and_gifs_use_only_their_thumbnails() -> Result<()> {
    let all = Settings::default();
    let target = |extra: Value| {
        let message: gouer::model::Message =
            serde_json::from_value(message(1, MEMBER, 0, extra)).unwrap();
        nsfw::target(&message, &all).map(|t| (t.kind, t.file_id))
    };
    let got = |kind: &str, file: &str| Some((kind.to_owned(), file.to_owned()));
    // A static sticker itself; animated and video stickers their thumbnail.
    let sticker = |animated: bool, video: bool| json!({"sticker":{"file_id":"stk","file_unique_id":"u-stk","is_animated":animated,"is_video":video,"thumbnail":thumb("stk-thumb","u-stk-thumb")}});
    assert_eq!(target(sticker(false, false)), got("sticker", "stk"));
    assert_eq!(target(sticker(true, false)), got("sticker", "stk-thumb"));
    assert_eq!(target(sticker(false, true)), got("sticker", "stk-thumb"));
    // Videos, GIFs and round videos: only the cover; none without one.
    for kind in ["video", "animation", "video_note"] {
        let mut extra = json!({});
        extra[kind] = json!({"file_id":"clip","file_unique_id":"u-clip","file_size":50_000_000,"thumbnail":thumb("clip-thumb","u-clip-thumb")});
        assert_eq!(target(extra), got("video", "clip-thumb"), "{kind}");
        let mut bare = json!({});
        bare[kind] = json!({"file_id":"clip","file_unique_id":"u-clip"});
        assert_eq!(target(bare), None, "{kind}");
    }
    // A GIF also carries a document: its cover still.
    assert_eq!(
        target(json!({
            "animation":{"file_id":"gif","file_unique_id":"u-gif","thumb":thumb("gif-thumb","u-gif-thumb")},
            "document":{"file_id":"gif","file_unique_id":"u-gif","mime_type":"video/mp4"}
        })),
        got("video", "gif-thumb")
    );
    // Files: a picture itself (its cover when over 5 MB), a video or GIF its
    // cover, anything else nothing.
    let document = |mime: &str, size: i64| json!({"document":{"file_id":"doc","file_unique_id":"u-doc","mime_type":mime,"file_size":size,"thumbnail":thumb("doc-thumb","u-doc-thumb")}});
    assert_eq!(target(document("image/png", 90_000)), got("photo", "doc"));
    assert_eq!(
        target(document("image/jpeg", 6 * 1024 * 1024)),
        got("photo", "doc-thumb")
    );
    assert_eq!(
        target(document("video/mp4", 90_000)),
        got("video", "doc-thumb")
    );
    assert_eq!(
        target(document("image/gif", 90_000)),
        got("video", "doc-thumb")
    );
    assert_eq!(target(document("application/zip", 90_000)), None);
    // A photo: the largest size within 1280 a side; the smallest when all are
    // larger; none over 5 MB.
    let sizes = |sides: &[(i64, i64)]| json!({"photo": sides.iter().map(|(w, h)| json!({"file_id":format!("p{w}"),"file_unique_id":format!("u{w}"),"width":w,"height":h})).collect::<Vec<_>>()});
    assert_eq!(
        target(sizes(&[(90, 60), (800, 533), (1280, 853), (2560, 1706)])),
        got("photo", "p1280")
    );
    assert_eq!(
        target(sizes(&[(2000, 1500), (3000, 2250)])),
        got("photo", "p2000")
    );
    let heavy = json!({"photo":[{"file_id":"p","file_unique_id":"u","width":800,"height":600,"file_size":6 * 1024 * 1024}]});
    assert_eq!(target(heavy), None);
    // In the group: the thumbnails are what is fetched.
    let (e, api, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    e.handle(&post(1, MEMBER, at, sticker(true, false)), at)
        .await?;
    e.handle(
        &post(2, MEMBER, at, json!({"video":{"file_id":"clip","file_unique_id":"u-clip","thumbnail":thumb("clip-thumb","u-clip-thumb")}})),
        at,
    )
    .await?;
    e.handle(
        &post(
            3,
            MEMBER,
            at,
            json!({"video":{"file_id":"bare","file_unique_id":"u-bare"}}),
        ),
        at,
    )
    .await?;
    e.handle(
        &post(4, MEMBER, at, json!({"sticker":{"file_id":"webp-stk","file_unique_id":"u-webp","is_animated":false,"is_video":false}})),
        at,
    )
    .await?;
    assert_eq!(looks(&e).await?.len(), 3);
    run(&e, at).await?;
    let mut fetched = api.downloads();
    fetched.sort();
    assert_eq!(fetched, ["clip-thumb", "stk-thumb", "webp-stk"]);
    // The WebP sticker went as it is.
    assert!(
        eyes.asked
            .lock()
            .unwrap()
            .contains(&"image/webp".to_owned())
    );
    Ok(())
}

#[tokio::test]
async fn administrators_whitelist_and_channel_forwards_are_looked_at_and_only_removed() -> Result<()>
{
    // 09-30, the user: 「要每张图都扫描」, these too; explicit pictures of
    // theirs go, nobody is punished.
    let (e, api, _) = setup().await?;
    ready(&e, muting()).await?;
    e.db.put_settings(&e.scope(CHAT), "cleanup", &json!({"whitelist":[FRIEND]}))
        .await?;
    let at = now();
    e.handle(&post(1, ADMIN, at, photo("porn-1", "u-1")), at)
        .await?;
    e.handle(&post(2, FRIEND, at, photo("porn-2", "u-2")), at)
        .await?;
    let mut forward = photo("porn-3", "u-3");
    forward["is_automatic_forward"] = json!(true);
    forward["sender_chat"] = json!({"id":-1009,"type":"channel","title":"频道"});
    forward["from"] = json!({"id":777000,"first_name":"Telegram"});
    e.handle(&post(3, 777000, at, forward), at).await?;
    e.handle(&post(4, MEMBER, at, photo("porn-4", "u-4")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 4);
    let effects = run(&e, at).await?;
    // Each explicit picture went (the administrator's too: the removal was
    // sent, not refused); only the member was muted.
    let deleted: Vec<i64> = api
        .calls()
        .iter()
        .filter(|(m, _)| m == "deleteMessage")
        .map(|(_, b)| b["message_id"].as_i64().unwrap())
        .collect();
    for id in [1, 2, 3, 4] {
        assert!(deleted.contains(&id), "{id}: {deleted:?}");
    }
    let muted: Vec<i64> = api
        .calls()
        .iter()
        .filter(|(m, _)| m == "restrictChatMember")
        .map(|(_, b)| b["user_id"].as_i64().unwrap())
        .collect();
    assert_eq!(muted, [MEMBER]);
    // The group is told, the channel by its title; removed, not punished.
    let told = texts(&effects);
    assert!(told.contains("频道"), "{told}");
    assert_eq!(told.matches("禁言").count(), 1, "{told}");
    // A kept verdict removes an exempt sender's picture at once, alone.
    let effects = e
        .handle(&post(5, FRIEND, at, photo("porn-5", "u-4")), at)
        .await?;
    assert!(methods(&effects).contains(&"deleteMessage"), "{effects:?}");
    assert!(
        !methods(&effects).contains(&"restrictChatMember"),
        "{effects:?}"
    );
    Ok(())
}

#[tokio::test]
async fn kinds_switched_off_are_not_checked_and_one_kind_must_stay() -> Result<()> {
    let (e, _, _) = setup().await?;
    ready(
        &e,
        Settings {
            photos: false,
            ..Default::default()
        },
    )
    .await?;
    let at = now();
    e.handle(&post(1, MEMBER, at, photo("porn-1", "u-1")), at)
        .await?;
    assert!(looks(&e).await?.is_empty());
    e.handle(
        &post(
            2,
            MEMBER,
            at,
            json!({"sticker":{"file_id":"stk","file_unique_id":"u-stk"}}),
        ),
        at,
    )
    .await?;
    assert_eq!(looks(&e).await?.len(), 1);
    // Switched on, the last kind cannot be switched off.
    e.handle(&click(3, OWNER, &format!("f:{CHAT}:nsfw:stickers")), at)
        .await?;
    assert!(!stored(&e).await?.stickers);
    let refused = e
        .handle(&click(4, OWNER, &format!("f:{CHAT}:nsfw:videos")), at)
        .await
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "至少要檢查一種內容（圖片、貼紙或影片封面）。"
    );
    assert!(stored(&e).await?.videos);
    // Nor switched on with every kind off.
    e.db.put_settings(
        &e.scope(CHAT),
        nsfw::MODULE,
        &Settings {
            photos: false,
            stickers: false,
            videos: false,
            ..Default::default()
        },
    )
    .await?;
    assert!(
        e.handle(&click(5, OWNER, &format!("s:{CHAT}:nsfw:enabled:true")), at)
            .await
            .is_err()
    );
    assert!(!stored(&e).await?.enabled);
    Ok(())
}

#[tokio::test]
async fn oversized_and_unreadable_pictures_pass_and_count_as_failures() -> Result<()> {
    let (e, api, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    // Marked over 5 MB: not even fetched.
    let heavy = json!({"photo":[{"file_id":"porn-heavy","file_unique_id":"u-heavy","width":800,"height":600,"file_size":6 * 1024 * 1024}]});
    e.handle(&post(1, MEMBER, at, heavy), at).await?;
    assert!(looks(&e).await?.is_empty());
    // Over 5 MB when fetched, or no picture: passed at once (another try
    // would not do better), counted as failures.
    e.handle(&post(2, MEMBER, at, photo("porn-big", "u-big")), at)
        .await?;
    e.handle(&post(3, MEMBER, at, photo("porn-junk", "u-junk")), at)
        .await?;
    assert!(run(&e, at).await?.is_empty());
    assert_eq!(eyes.asked(), 0);
    assert_eq!(api.downloads().len(), 2);
    // The model gives nothing usable: tried again 10 and then 30 seconds
    // later (09-30), then passed, not kept.
    *eyes.silent.lock().unwrap() = true;
    e.handle(&post(4, MEMBER, at, photo("porn-4", "u-4")), at)
        .await?;
    assert!(run(&e, at).await?.is_empty());
    assert_eq!(eyes.asked(), 1);
    assert_eq!(usage(&e, at).await?.failed, 2);
    assert!(run(&e, at + 10).await?.is_empty());
    assert_eq!(eyes.asked(), 2);
    assert!(run(&e, at + 40).await?.is_empty());
    assert_eq!(eyes.asked(), 3);
    assert!(run(&e, at + 100).await?.is_empty());
    assert_eq!(eyes.asked(), 3);
    assert!(nsfw::cached(&e.db, &e.tenant, "u-4", at).await?.is_none());
    assert_eq!(
        usage(&e, at).await?,
        Usage {
            checks: 0,
            blocked: 0,
            skipped: 0,
            failed: 3
        }
    );
    assert!(
        !api.calls()
            .iter()
            .any(|(m, _)| m == "deleteMessage" || m == "sendMessage")
    );
    assert!(looks(&e).await?.iter().all(|(_, state)| state == "done"));
    Ok(())
}

/// Member's explicit picture `id` (a picture of its own), looked at.
async fn explicit(e: &Engine, id: i64, at: i64) -> Result<Vec<Effect>> {
    e.handle(
        &post(
            id,
            MEMBER,
            at,
            photo(&format!("porn-{id}"), &format!("u-{id}")),
        ),
        at,
    )
    .await?;
    run(e, at).await
}

#[tokio::test]
async fn penalties_follow_the_settings() -> Result<()> {
    let (e, api, _) = setup().await?;
    let at = now();
    // A mute of the set length.
    ready(
        &e,
        Settings {
            mute_seconds: 3600,
            ..muting()
        },
    )
    .await?;
    let effects = explicit(&e, 1, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert_eq!(effects[1].body["until_date"], at + 3600);
    assert!(texts(&effects).contains("已删除并禁言 1 小时"));
    // Warnings first: removed and warned, the third time muted (for the
    // default 365 days, said in days).
    switch_on(
        &e,
        Settings {
            penalty: Penalty::Warn,
            ..Default::default()
        },
    )
    .await?;
    let effects = explicit(&e, 2, at).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert!(texts(&effects).contains("(1/3)"), "{effects:?}");
    assert_eq!(warnings::count_at(&e, &e.scope(CHAT), MEMBER, at).await?, 1);
    explicit(&e, 3, at).await?;
    let effects = explicit(&e, 4, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert_eq!(effects[1].body["until_date"], at + 365 * DAY);
    // The one warning notice (09-29 R47).
    assert!(
        texts(&effects).contains("⚠️ 用户")
            && texts(&effects).contains("(3/3)，达到上限，已禁言 365 天。"),
        "{effects:?}"
    );
    // Where a group cannot mute (a basic group), only removed.
    *api.kind.lock().unwrap() = "group".into();
    let basic = |id: i64| {
        let mut update = post(
            id,
            MEMBER,
            at,
            photo(&format!("porn-{id}"), &format!("u-{id}")),
        );
        update.message.as_mut().unwrap().chat.kind = "group".into();
        update
    };
    switch_on(&e, muting()).await?;
    e.handle(&basic(5), at).await?;
    let effects = run(&e, at).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert!(texts(&effects).contains("，已删除。"), "{effects:?}");
    assert!(
        api.calls()
            .iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 5)
    );
    // So is a warning's mute at the limit: removed, and the warning said.
    switch_on(
        &e,
        Settings {
            penalty: Penalty::Warn,
            ..Default::default()
        },
    )
    .await?;
    for id in [50, 51] {
        e.handle(&basic(id), at).await?;
        run(&e, at).await?;
    }
    e.handle(&basic(52), at).await?;
    let effects = run(&e, at).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert!(
        texts(&effects).contains("(3/3)，达到上限，已删除消息。"),
        "{effects:?}"
    );
    assert!(api.calls().iter().any(|(m, b)| {
        m == "sendMessage"
            && b["text"]
                .as_str()
                .is_some_and(|t| t.contains("(3/3)，达到上限，已删除消息"))
    }));
    assert_eq!(warnings::count_at(&e, &e.scope(CHAT), MEMBER, at).await?, 0);
    *api.kind.lock().unwrap() = String::new();
    // Without the notice nothing is said; the notice's life is the group's.
    switch_on(
        &e,
        Settings {
            penalty: Penalty::Kick,
            notice: false,
            ..Default::default()
        },
    )
    .await?;
    let effects = explicit(&e, 6, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "banChatMember", "unbanChatMember"]
    );
    switch_on(
        &e,
        Settings {
            penalty: Penalty::Ban,
            notice_after: 30,
            ..Default::default()
        },
    )
    .await?;
    let effects = explicit(&e, 7, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "banChatMember", "sendMessage"]
    );
    assert!(texts(&effects).contains("已删除并封禁"));
    assert_eq!(effects[2].body["_after_send"]["delete_after"], 30);
    Ok(())
}

#[tokio::test]
async fn a_verdict_too_late_to_act_counts_nothing() -> Result<()> {
    let (e, _, _) = setup().await?;
    ready(
        &e,
        Settings {
            penalty: Penalty::Warn,
            ..Default::default()
        },
    )
    .await?;
    let at = now();
    let audits = || async {
        sqlx::query_scalar::<_, i64>(
            &e.db
                .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='nsfw_blocked'"),
        )
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await
    };
    e.handle(&post(1, MEMBER, at, photo("porn-1", "u-1")), at)
        .await?;
    // The look runs five minutes after the message (retries, a restart):
    // the removal could no longer be sent, so no warning, audit or 「拦截」.
    let late = at + 300;
    assert!(run(&e, late).await?.is_empty());
    assert_eq!(
        warnings::count_at(&e, &e.scope(CHAT), MEMBER, late).await?,
        0
    );
    assert_eq!(audits().await?, 0);
    assert_eq!(
        usage(&e, late).await?,
        Usage {
            checks: 1,
            ..Default::default()
        }
    );
    assert_eq!(looks(&e).await?[0].1, "done");
    // A kept verdict on a message that arrives that late: nothing either.
    let effects = e
        .handle(&post(2, FRIEND, at, photo("porn-2", "u-1")), late)
        .await?;
    assert!(!methods(&effects).contains(&"deleteMessage"), "{effects:?}");
    assert_eq!(
        warnings::count_at(&e, &e.scope(CHAT), FRIEND, late).await?,
        0
    );
    assert_eq!(audits().await?, 0);
    // In time it acts.
    let effects = e
        .handle(&post(3, FRIEND, late, photo("porn-3", "u-1")), late)
        .await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert_eq!(audits().await?, 1);
    Ok(())
}

#[tokio::test]
async fn there_is_no_daily_limit_and_the_queue_bounds_the_cost() -> Result<()> {
    // 09-30, the user: 「拿掉上限」. A stored daily limit and the owners'
    // count no longer stop a look; the owners' 0 still pauses it.
    let (e, api, eyes) = setup().await?;
    ready(
        &e,
        Settings {
            daily_limit: 2,
            ..Default::default()
        },
    )
    .await?;
    owners_ai(&e, vision(1)).await?;
    let at = now();
    for id in 1..=5 {
        e.handle(
            &post(
                id,
                MEMBER,
                at,
                photo(&format!("safe-{id}"), &format!("u-{id}")),
            ),
            at,
        )
        .await?;
    }
    assert_eq!(looks(&e).await?.len(), 5);
    run(&e, at).await?;
    assert_eq!(eyes.asked(), 5);
    assert_eq!(usage(&e, at).await?.skipped, 0);
    let shown = page(
        &e.handle(&click(6, OWNER, &format!("m:{CHAT}:nsfw")), at)
            .await?,
        &api,
    );
    let text = shown["text"].as_str().unwrap();
    assert!(
        text.contains("已检查 5 张") && text.contains("不限张数"),
        "{text}"
    );
    let owners = texts(&e.handle(&private(7, OWNER, "/ai"), at).await?);
    assert!(
        owners.contains("不限张数（填 0 暂停） · 今日已用 5"),
        "{owners}"
    );
    // The owners' 0 pauses it.
    owners_ai(&e, vision(0)).await?;
    e.handle(&post(8, MEMBER, at, photo("safe-8", "u-8")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 5);
    // Sixty waiting in the group: the next passes.
    owners_ai(&e, vision(1000)).await?;
    for n in 0..60 {
        e.db.enqueue(
            &format!("{}:nsfw:{CHAT}:{}:held", e.tenant, 100 + n),
            &e.scope(CHAT),
            nsfw::KIND,
            &json!({}),
            at + DAY,
        )
        .await?;
    }
    let before = looks(&e).await?.len();
    e.handle(&post(9, MEMBER, at, photo("safe-9", "u-9")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), before);
    assert_eq!(usage(&e, at).await?.skipped, 1);
    Ok(())
}

#[tokio::test]
async fn a_failed_look_is_tried_again_and_the_picture_still_removed() -> Result<()> {
    // 09-30: 9 of 12 pictures in 基地群 passed because the service did not
    // answer; now a look is tried again while its removal can still be sent.
    let (e, api, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    *eyes.failing.lock().unwrap() = 1;
    e.handle(&post(1, MEMBER, at, photo("porn-1", "u-1")), at)
        .await?;
    assert!(run(&e, at).await?.is_empty());
    assert_eq!(eyes.asked(), 1);
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    // Ten seconds later: rated, removed, muted.
    run(&e, at + 10).await?;
    assert_eq!(eyes.asked(), 2);
    assert!(api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    assert!(api.calls().iter().any(|(m, _)| m == "restrictChatMember"));
    assert_eq!(usage(&e, at).await?.failed, 0);
    // Too late for the removal to be sent: not tried again, it passes.
    *eyes.failing.lock().unwrap() = 1;
    let late = at - 250;
    e.handle(&post(2, MEMBER, late, photo("porn-2", "u-2")), at)
        .await?;
    run(&e, at).await?;
    assert_eq!(eyes.asked(), 3);
    run(&e, at + 10).await?;
    assert_eq!(eyes.asked(), 3);
    assert_eq!(usage(&e, at).await?.failed, 1);
    Ok(())
}

#[tokio::test]
async fn the_owner_switch_pauses_checks_and_queued_jobs_act_on_nothing() -> Result<()> {
    let (e, api, eyes) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    e.handle(&post(1, MEMBER, at, photo("porn-1", "u-1")), at)
        .await?;
    // The owners switch AI off before the look runs: nothing is done.
    let config = ServiceConfig {
        enabled: false,
        ..ai::service_config(&e.db, &e.tenant).await?.0
    };
    e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
        .await?;
    assert!(run(&e, at).await?.is_empty());
    let states: Vec<String> = looks(&e).await?.into_iter().map(|(_, s)| s).collect();
    assert_eq!(states, ["done"]);
    assert_eq!(eyes.asked(), 0);
    assert!(api.downloads().is_empty());
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    // New pictures are not queued; the group keeps its switch.
    e.handle(&post(2, MEMBER, at, photo("porn-2", "u-2")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 1);
    assert!(stored(&e).await?.enabled);
    // Clearing the vision model pauses it the same way.
    owners_ai(
        &e,
        ServiceConfig {
            vision_model: String::new(),
            ..vision(1000)
        },
    )
    .await?;
    e.handle(&post(3, MEMBER, at, photo("porn-3", "u-3")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 1);
    // A look waiting for its turn (both taken) when the owners switch AI
    // off: once it has one, it finds AI off and sends nothing anywhere.
    owners_ai(&e, vision(1000)).await?;
    e.handle(&post(4, MEMBER, at, photo("porn-4", "u-4")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 2);
    let mut held = vec![];
    for _ in 0..2 {
        held.push(e.ai.vision_slot().await.unwrap());
    }
    let pause = async {
        // The look is running (and so waiting for its turn) before the owners act.
        while !looks(&e).await?.iter().any(|(_, state)| state == "running") {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let config = ServiceConfig {
            enabled: false,
            ..ai::service_config(&e.db, &e.tenant).await?.0
        };
        e.db.put_settings(&ai::service_scope(&e.tenant), ai::SERVICE, &config)
            .await?;
        drop(held);
        anyhow::Ok(())
    };
    let (effects, paused) = tokio::join!(run(&e, at), pause);
    paused?;
    assert!(effects?.is_empty());
    assert_eq!(eyes.asked(), 0);
    assert!(api.downloads().is_empty());
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    assert!(looks(&e).await?.iter().all(|(_, state)| state == "done"));
    Ok(())
}

#[tokio::test]
async fn an_administrators_test_only_reports() -> Result<()> {
    let (e, api, eyes) = setup().await?;
    // The group's check stays off: a test does not need it.
    owners_ai(&e, vision(1000)).await?;
    let at = now();
    let picture = message(7, MEMBER, at - 10, photo("porn-7", "u-7"));
    let test = |id: i64, word: &str| {
        let mut update = post(id, ADMIN, at, json!({"text":word}));
        update.message.as_mut().unwrap().reply_to_message =
            Some(Box::new(serde_json::from_value(picture.clone()).unwrap()));
        update
    };
    let effects = e.handle(&test(10, "测图"), at).await?;
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(looks(&e).await?.len(), 1);
    let effects = run(&e, at).await?;
    assert_eq!(methods(&effects), ["sendMessage"]);
    let report = effects[0].body["text"].as_str().unwrap();
    assert!(
        report.contains("色情检测测试") && report.contains("95%") && report.contains("门槛 80%"),
        "{report}"
    );
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 10);
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    assert_eq!(eyes.asked(), 1);
    // In Traditional too; the kept verdict answers.
    e.handle(&test(11, "測圖"), at).await?;
    let effects = run(&e, at).await?;
    let report = effects[0].body["text"].as_str().unwrap();
    assert!(
        report.contains("95%") && report.contains("缓存"),
        "{report}"
    );
    assert_eq!(eyes.asked(), 1);
    // A reply to a text, or a member's 「测图」, is only chat.
    let mut chat = post(12, ADMIN, at, json!({"text":"测图"}));
    chat.message.as_mut().unwrap().reply_to_message = Some(Box::new(
        serde_json::from_value(message(8, MEMBER, at, json!({"text":"hi"}))).unwrap(),
    ));
    e.handle(&chat, at).await?;
    let mut member = test(13, "测图");
    member.message.as_mut().unwrap().from.as_mut().unwrap().id = FRIEND;
    e.handle(&member, at).await?;
    assert_eq!(looks(&e).await?.len(), 2);
    // Without the owners' vision: why, and where to fix it.
    owners_ai(&e, ServiceConfig::default()).await?;
    let effects = e.handle(&test(14, "测图"), at).await?;
    assert!(texts(&effects).contains("/ai"), "{effects:?}");
    assert_eq!(looks(&e).await?.len(), 2);
    // A failed look says why (09-30), and is not tried again: whoever
    // tests asks again.
    owners_ai(&e, vision(1000)).await?;
    *eyes.why.lock().unwrap() = Some(AiError::Timeout);
    let picture_two = message(9, MEMBER, at - 10, photo("porn-9", "u-9"));
    let mut timed_out = post(15, ADMIN, at, json!({"text":"测图"}));
    timed_out.message.as_mut().unwrap().reply_to_message =
        Some(Box::new(serde_json::from_value(picture_two).unwrap()));
    e.handle(&timed_out, at).await?;
    let effects = run(&e, at).await?;
    assert!(
        texts(&effects).contains("AI 服务超过 30 秒没有回应"),
        "{effects:?}"
    );
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 15);
    assert!(run(&e, at + 60).await?.is_empty());
    *eyes.why.lock().unwrap() = None;
    // Tests wait in the group's queue: past it, the answer says so and
    // nothing is queued.
    for n in 0..60 {
        e.db.enqueue(
            &format!("{}:nsfw:{CHAT}:{}:held", e.tenant, 100 + n),
            &e.scope(CHAT),
            nsfw::KIND,
            &json!({}),
            at + 86_400,
        )
        .await?;
    }
    let before = looks(&e).await?.len();
    let effects = e.handle(&test(16, "测图"), at).await?;
    assert!(texts(&effects).contains("判读名额已满"), "{effects:?}");
    assert_eq!(looks(&e).await?.len(), before);
    Ok(())
}

#[tokio::test]
async fn edited_messages_are_checked_only_when_the_picture_changes() -> Result<()> {
    let (e, _, _) = setup().await?;
    ready(&e, muting()).await?;
    let at = now();
    e.handle(&post(1, MEMBER, at, photo("safe-1", "u-1")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 1);
    // Only the caption changed: the same look.
    let mut caption = photo("safe-1", "u-1");
    caption["caption"] = json!("new words");
    e.handle(&edit(2, 1, MEMBER, at, caption), at).await?;
    assert_eq!(looks(&e).await?.len(), 1);
    // Another picture in its place: looked at too.
    e.handle(&edit(3, 1, MEMBER, at, photo("porn-2", "u-2")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 2);
    let effects = run(&e, at).await?;
    assert_eq!(methods(&effects)[0], "deleteMessage");
    assert_eq!(effects[0].body["message_id"], 1);
    // An edit that kept its picture (whose look is already queued) is not
    // queued again, nor counted as passed unchecked.
    e.handle(&post(4, MEMBER, at, photo("safe-4", "u-4")), at)
        .await?;
    assert_eq!(looks(&e).await?.len(), 3);
    let mut caption = photo("safe-4", "u-4");
    caption["caption"] = json!("again");
    e.handle(&edit(5, 4, MEMBER, at, caption), at).await?;
    assert_eq!(looks(&e).await?.len(), 3);
    assert_eq!(usage(&e, at).await?.skipped, 0);
    Ok(())
}

#[tokio::test]
async fn the_page_and_sub_pages_render_in_every_language() -> Result<()> {
    let (e, api, _) = setup().await?;
    let module = settings::module(nsfw::MODULE)?;
    // The daily limit is gone from the page (09-30).
    // 延後刪除 and 有頭銜不處理 joined it (10-03).
    assert_eq!(module.fields.len(), 13);
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
            .await?;
        // The management panel: 色情检测 beside 闪退屏蔽.
        let panel = page(
            &e.handle(&click(1, OWNER, &format!("manage:{CHAT}")), now())
                .await?,
            &api,
        );
        let row = callbacks(&panel)
            .into_iter()
            .find(|row| row.contains(&format!("m:{CHAT}:nsfw")))
            .unwrap();
        assert_eq!(
            row,
            [format!("m:{CHAT}:nsfw"), format!("m:{CHAT}:quickleave")],
            "{language}"
        );
        let mut controls = vec![];
        for sub in ["", ":pen", ":notice"] {
            let shown = page(
                &e.handle(&click(2, OWNER, &format!("m:{CHAT}:nsfw{sub}")), now())
                    .await?,
                &api,
            );
            assert!(
                !shown.to_string().contains('…'),
                "missing label: {language}{sub}"
            );
            for data in callbacks(&shown).into_iter().flatten() {
                assert!(data.len() <= 64, "{data}");
                controls.push(data);
            }
            if sub.is_empty() {
                let text = shown["text"].as_str().unwrap();
                // Not ready: the owners' switch and how to turn it on.
                assert!(text.contains("/ai"), "{language}: {text}");
                if language == "zh-CN" {
                    for part in [
                        "色情检测",
                        "灵敏度: 标准（分数达 80% 即处置）",
                        // 10-03: a warning first, by default.
                        "惩罚: 警告",
                        "延后删除: 立刻",
                        "有头衔不处理: ",
                        "├ 图片 ✅",
                        "└ 视频与 GIF（封面） ✅",
                        "已检查 0 张 · 拦截 0 · 略过 0 · 失败 0（不限张数）",
                        "管理员、白名单和频道转发的图也检查",
                        "「测图」",
                    ] {
                        assert!(text.contains(part), "{part}: {text}");
                    }
                }
            }
        }
        for field in &module.fields {
            let target = format!(":{CHAT}:nsfw:{}", field.key);
            assert!(
                controls.iter().any(|c| {
                    matches!(c.as_bytes().first(), Some(b'f' | b's' | b'p'))
                        && (c[1..] == target || c[1..].starts_with(&format!("{target}:")))
                }),
                "{language}/{} has no control",
                field.key
            );
        }
    }
    Ok(())
}

#[test]
fn pictures_are_prepared_within_limits() {
    // Noise does not compress: a PNG well over 400 KB.
    let noise = |width: u32, height: u32| {
        let mut seed: u32 = 12345;
        let image = image::RgbImage::from_fn(width, height, |_, _| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let [a, b, c, _] = seed.to_le_bytes();
            image::Rgb([a, b, c])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let dimensions = |bytes: &[u8]| {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap()
    };
    // Large and long: scaled to 1024 and sent as JPEG.
    let large = noise(1400, 900);
    assert!(large.len() > 400 * 1024);
    let (out, mime) = nsfw::prepare(&large).unwrap();
    assert_eq!((mime, &out[..3]), ("image/jpeg", &[0xFF, 0xD8, 0xFF][..]));
    assert_eq!(dimensions(&out), (1024, 658));
    // Large but not long: re-encoded, not enlarged.
    let (out, mime) = nsfw::prepare(&noise(600, 600)).unwrap();
    assert_eq!((mime, dimensions(&out)), ("image/jpeg", (600, 600)));
    // Small: as it is.
    let small = png(b"");
    assert_eq!(nsfw::prepare(&small), Some((small.clone(), "image/png")));
    // WebP (not decoded here) as it is; GIF and other bytes not at all.
    let sticker = webp(b"stk");
    assert_eq!(nsfw::sniff(&sticker), Some("image/webp"));
    assert_eq!(
        nsfw::prepare(&sticker),
        Some((sticker.clone(), "image/webp"))
    );
    assert_eq!(nsfw::prepare(b"GIF89a\x01\x00\x01\x00"), None);
    assert_eq!(nsfw::prepare(b"not a picture"), None);
    // Beyond the decoding bounds, or broken: not sent.
    let wide = {
        let image = image::GrayImage::new(9000, 1);
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    assert_eq!(nsfw::prepare(&wide), None);
    assert_eq!(nsfw::prepare(&large[..64]), None);
    // A small file of a large picture: scaled within the decoding bound (64
    // MB), refused beyond it (4100×4100 RGBA unpacks into 67 MB).
    let flat = |width: u32, height: u32, color: image::ExtendedColorType| {
        use image::ImageEncoder;
        let raw = vec![0u8; (width * height) as usize * color.bits_per_pixel() as usize / 8];
        let mut out = vec![];
        image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&raw, width, height, color)
        .unwrap();
        out
    };
    let long = flat(3000, 2000, image::ExtendedColorType::L8);
    assert!(long.len() < 400 * 1024);
    let (out, mime) = nsfw::prepare(&long).unwrap();
    assert_eq!((mime, dimensions(&out)), ("image/jpeg", (1024, 683)));
    let huge = flat(4100, 4100, image::ExtendedColorType::Rgba8);
    assert!(huge.len() < 1024 * 1024);
    assert_eq!(nsfw::prepare(&huge), None);
}

/// 10-03 業主: by default an explicit picture is removed with a warning, and
/// the third mutes for as long as the group set; nobody is kicked.
#[tokio::test]
async fn by_default_three_warnings_then_a_mute_of_the_set_length() -> Result<()> {
    let (e, api, _) = setup().await?;
    let at = now();
    ready(
        &e,
        Settings {
            mute_seconds: 7200,
            ..Settings::default()
        },
    )
    .await?;
    for (id, count) in [(1, "(1/3)"), (2, "(2/3)")] {
        let effects = explicit(&e, id, at).await?;
        assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
        assert!(texts(&effects).contains(count), "{effects:?}");
    }
    let effects = explicit(&e, 3, at).await?;
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    assert_eq!(effects[1].body["until_date"], at + 7200);
    assert!(
        !api.calls()
            .iter()
            .any(|(m, _)| m == "banChatMember" || m == "unbanChatMember")
    );
    Ok(())
}

/// 10-03 業主: whoever carries Telegram's own title is not looked at at all;
/// with the switch off they are, as anyone.
#[tokio::test]
async fn senders_with_a_telegram_title_are_not_looked_at() -> Result<()> {
    let (e, _, _) = setup().await?;
    let at = now();
    ready(&e, Settings::default()).await?;
    let mut titled = photo("porn-1", "u-porn");
    titled["sender_tag"] = json!("认证商家");
    e.handle(&post(1, MEMBER, at, titled.clone()), at).await?;
    assert!(looks(&e).await?.is_empty());
    assert!(run(&e, at).await?.is_empty());
    // Without a title: looked at, removed and warned.
    let effects = explicit(&e, 2, at).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    // The switch off: the title spares nobody.
    switch_on(
        &e,
        Settings {
            skip_titled: false,
            ..Settings::default()
        },
    )
    .await?;
    e.handle(&post(3, FRIEND, at, titled), at).await?;
    let effects = run(&e, at).await?;
    assert_eq!(methods(&effects)[0], "deleteMessage");
    assert_eq!(effects[0].body["message_id"], 3);
    Ok(())
}

/// 10-03 業主: 延後刪除. The explicit picture stays for the set time; the
/// removal, the warning and the notice come then, and are still sent though
/// the usual five minutes are long past.
#[tokio::test]
async fn explicit_pictures_are_removed_after_the_set_delay() -> Result<()> {
    let (e, api, _) = setup().await?;
    let at = now();
    ready(
        &e,
        Settings {
            delete_after: 900,
            ..Settings::default()
        },
    )
    .await?;
    e.handle(&post(1, MEMBER, at, photo("porn-1", "u-porn")), at)
        .await?;
    // Judged explicit, and left for now.
    assert!(run(&e, at).await?.is_empty());
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    assert!(
        looks(&e)
            .await?
            .iter()
            .any(|(id, state)| id.contains(":nsfwdue:") && state == "pending")
    );
    // Not before its time.
    assert!(run(&e, at + 899).await?.is_empty());
    assert!(!api.calls().iter().any(|(m, _)| m == "deleteMessage"));
    // Then removed and warned.
    let effects = run(&e, at + 900).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert!(texts(&effects).contains("(1/3)"), "{effects:?}");
    assert!(
        api.calls()
            .iter()
            .any(|(m, b)| m == "deleteMessage" && b["message_id"] == 1),
        "{:?}",
        api.calls()
    );
    // The same picture again (its verdict kept): it waits as well.
    let effects = e
        .handle(
            &post(2, MEMBER, at + 1000, photo("porn-1", "u-porn")),
            at + 1000,
        )
        .await?;
    assert!(!methods(&effects).contains(&"deleteMessage"), "{effects:?}");
    let effects = run(&e, at + 1900).await?;
    assert_eq!(methods(&effects)[0], "deleteMessage");
    assert_eq!(effects[0].body["message_id"], 2);
    // More than two days is refused.
    assert!(
        Settings {
            delete_after: 172_741,
            ..Settings::default()
        }
        .validate()
        .is_err()
    );
    Ok(())
}
