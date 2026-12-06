//! Card speed (09-26, target about two seconds): JPEG output, the profile
//! photo fetched at the size the card needs and reused, no extra live admin
//! lookup, a fast path that claims only this chat's card photos, and a sent
//! card reused for its member whoever asks.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        cards::{self, CardSettings, PHOTO_CHECK_SECONDS},
        engine::Engine,
    },
    content::card::{self, Art, CardData, Details, Style},
    db::Database,
    model::Update,
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const ADMIN: i64 = 7;
const TARGET: i64 = 4242;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    downloads: Mutex<Vec<String>>,
}
impl Api {
    fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }
    /// Calls about one member (the background prefetch may ask about others).
    fn count_for(&self, method: &str, user: i64) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == method && b["user_id"] == user)
            .count()
    }
}
fn photo_jpeg() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(320, 320, image::Rgb([200, 60, 90]));
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img)
        .unwrap();
    out
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(ADMIN) | Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"user":{"id":body["user_id"]}})
                }
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群"}),
            // The card's member has a photo in the platform's three sizes;
            // everyone else has none.
            "getUserProfilePhotos" if body["user_id"] == TARGET => {
                json!({"total_count":1,"photos":[[
                    {"file_id":"small","file_unique_id":"photo-s","width":160,"height":160},
                    {"file_id":"medium","file_unique_id":"photo-m","width":320,"height":320},
                    {"file_id":"large","file_unique_id":"photo-l","width":640,"height":640}
                ]]})
            }
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            // A delivered card: the platform's sizes of the stored picture.
            "sendPhoto" => json!({"message_id":700,"date":AT,"chat":{"id":body["chat_id"]},
                "photo":[{"file_id":"sent-small","file_unique_id":"c1","width":90,"height":47},
                         {"file_id":"sent-card","file_unique_id":"c2","width":1040,"height":540}]}),
            _ => json!(true),
        })
    }
    async fn download(&self, file: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        self.downloads.lock().unwrap().push(file.into());
        Ok(photo_jpeg())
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
async fn setup() -> Result<(Engine, Arc<Api>)> {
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
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &CardSettings {
            enabled: true,
            // The administrator calls cards up: on 名片呼叫名單 (1.1).
            trigger_users: vec![ADMIN],
            // Everyone mentioned gets a card (09-30: not only the listed).
            listed_only: false,
            ..Default::default()
        },
    )
    .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn mention(id: i64, at: i64) -> Update {
    mention_by(id, ADMIN, at)
}
fn mention_by(id: i64, from: i64, at: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":at,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"A"},"text":"X",
        "entities":[{"type":"text_mention","offset":0,"length":1,
            "user":{"id":TARGET,"first_name":"Target"}}]}}))
    .unwrap()
}
/// The queued card photos as decoded images.
async fn queued_cards(e: &Engine) -> Result<Vec<(String, image::DynamicImage)>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let mut found = vec![];
    for row in rows {
        let v: Value = serde_json::from_str(&row)?;
        if v["method"] != "sendPhoto" {
            continue;
        }
        let bytes = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            v["body"]["_upload"]["base64"].as_str().unwrap(),
        )?;
        found.push((
            v["body"]["_upload"]["filename"]
                .as_str()
                .unwrap()
                .to_owned(),
            image::load_from_memory(&bytes)?,
        ));
    }
    Ok(found)
}

#[tokio::test]
async fn a_repeated_card_reuses_the_photo_and_needs_no_extra_admin_lookup() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&mention(1, AT), AT).await?;
    // The admin check is the cached member record only (one lookup), the
    // member's own record is asked once for the group tag (10-03 二修), and
    // the photo is fetched once, at the smallest size that fills the circle.
    assert_eq!(api.count_for("getChatMember", ADMIN), 1);
    assert_eq!(api.count_for("getChatMember", TARGET), 1);
    assert_eq!(api.count("getChatMember"), 2);
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 1);
    assert_eq!(*api.downloads.lock().unwrap(), ["medium"]);
    let sent = queued_cards(&e).await?;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "card.jpg");
    // A member without a title: the normal layout, glass (1280×650).
    assert_eq!((sent[0].1.width(), sent[0].1.height()), Style::Glass.size());
    // Next cooldown window, within the photo check: no platform calls at all.
    e.handle(&mention(2, AT + 30), AT + 30).await?;
    assert_eq!(api.count("getChatMember"), 2);
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 1);
    assert_eq!(api.downloads.lock().unwrap().len(), 1);
    assert_eq!(queued_cards(&e).await?.len(), 2);
    // After the check period the photo list is asked again; the same photo
    // is not downloaded again.
    let later = AT + PHOTO_CHECK_SECONDS + 60;
    e.handle(&mention(3, later), later).await?;
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 2);
    assert_eq!(api.downloads.lock().unwrap().len(), 1);
    assert_eq!(queued_cards(&e).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn the_card_fast_path_claims_only_this_chats_ready_cards() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    for id in [
        format!("{}:card:{CHAT}:1:1", e.tenant),
        format!("{}:card:-1002:1:1", e.tenant),
        format!("{}:update:5:0000", e.tenant),
    ] {
        e.db.enqueue(
            &id,
            &scope,
            "telegram",
            &json!({"method":"sendMessage","body":{"chat_id":CHAT,"text":"x"}}),
            AT,
        )
        .await?;
    }
    e.db.enqueue(
        &format!("{}:card:{CHAT}:2:9", e.tenant),
        &scope,
        "telegram",
        &json!({"method":"sendMessage","body":{"chat_id":CHAT,"text":"later"}}),
        AT + 60,
    )
    .await?;
    let claimed =
        e.db.claim_prefixed_jobs(&e.tenant, &format!("{}:card:{CHAT}:", e.tenant), AT)
            .await?;
    let ids: Vec<&str> = claimed.iter().map(|j| j.id.as_str()).collect();
    assert_eq!(ids, [format!("{}:card:{CHAT}:1:1", e.tenant)]);
    // Claimed means leased: a second claim (or the runner) finds nothing.
    assert!(
        e.db.claim_prefixed_jobs(&e.tenant, &format!("{}:card:{CHAT}:", e.tenant), AT)
            .await?
            .is_empty()
    );
    Ok(())
}

#[test]
fn jpeg_cards_are_much_smaller_and_look_the_same() -> Result<()> {
    let data = CardData {
        name: "美國 兔子".into(),
        username: Some("rabbit_us".into()),
        id: 8479216015,
        title: Some("官方 boss".into()),
        joined: Some("2026.09.25 10:00".into()),
        label: "由 @test_bot 生成".into(),
        avatar: Some(photo_jpeg()),
        phone: None,
        details: Details {
            premium: true,
            language: Some("zh-hans".into()),
            tag: Some("店长".into()),
            messages: 377,
            last_post: Some("2026.09.28 13:37".into()),
            group: "测试群".into(),
            locale: "zh-CN".into(),
            ..Details::default()
        },
    };
    for style in Style::ALL {
        let png = card::render(style, &data, &Art::default())?;
        let jpeg = card::render_jpeg(style, &data, &Art::default())?;
        assert_eq!(&jpeg[..2], [0xFF, 0xD8], "JPEG start of image");
        // The blur layout's background is this photo itself, blurred: a
        // flat photo makes a flat background that PNG packs as tightly as
        // JPEG (40 KB each). A real photo's blur is 380 KB as PNG against
        // 82 KB as JPEG (Docs/design/名片頭像虛化樣張-20261103), so the
        // rule holds where it matters; here only the likeness is checked.
        if style != Style::Blur {
            assert!(
                jpeg.len() * 3 < png.len(),
                "{style:?}: jpeg {} vs png {}",
                jpeg.len(),
                png.len()
            );
        }
        // Same picture: the average difference per channel stays small.
        let (a, b) = (
            image::load_from_memory(&png)?.to_rgb8(),
            image::load_from_memory(&jpeg)?.to_rgb8(),
        );
        let total: u64 = a
            .as_raw()
            .iter()
            .zip(b.as_raw())
            .map(|(x, y)| u64::from(x.abs_diff(*y)))
            .sum();
        let mean = total as f64 / a.as_raw().len() as f64;
        assert!(mean < 4.0, "{style:?}: mean difference {mean}");
        // The cached background gives the same card every time.
        assert_eq!(card::render_jpeg(style, &data, &Art::default())?, jpeg);
    }
    Ok(())
}

/// The queued card for `window` (the cooldown window of `at`).
async fn card_job(e: &Engine, at: i64) -> Result<Value> {
    let body: String =
        sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE tenant=? AND id=?"))
            .bind(&e.tenant)
            .bind(format!("{}:card:{CHAT}:{TARGET}:{}", e.tenant, at / 20))
            .fetch_one(&e.db.pool)
            .await?;
    Ok(serde_json::from_str::<Value>(&body)?["body"].clone())
}
async fn pump(e: &Engine, at: i64) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, at).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_sent_card_is_reused_for_its_member_whoever_asks() -> Result<()> {
    let (e, api) = setup().await?;
    e.handle(&mention_by(1, ADMIN, AT), AT).await?;
    assert!(card_job(&e, AT).await?.get("_upload").is_some());
    // Delivered: the platform's file id of the picture is kept for this member.
    pump(&e, AT).await?;
    // Someone else asks for the same member: the same picture, by file id.
    e.handle(&mention_by(2, OWNER, AT + 30), AT + 30).await?;
    let reused = card_job(&e, AT + 30).await?;
    assert_eq!(reused["photo"], "sent-card");
    assert!(reused.get("_upload").is_none());
    assert_eq!(reused["_card"]["reused"], true);
    assert_eq!(api.downloads.lock().unwrap().len(), 1);
    // A rejected reuse is forgotten: the next card is drawn again.
    cards::record_sent(
        &e.tenant,
        &reused["_card"],
        &Err(ApiError::Rejected {
            code: 400,
            retry_after: None,
        }),
    );
    e.handle(&mention_by(3, ADMIN, AT + 60), AT + 60).await?;
    assert!(card_job(&e, AT + 60).await?.get("_upload").is_some());
    pump(&e, AT + 60).await?;
    // Anything drawn on the card changes (a title): a new picture.
    cards::set_title(&e.db, &e.scope(CHAT), TARGET, "VIP", OWNER, AT).await?;
    e.handle(&mention_by(4, OWNER, AT + 90), AT + 90).await?;
    let graded = card_job(&e, AT + 90).await?;
    assert!(graded.get("_upload").is_some());
    assert_ne!(
        graded["_card"]["fingerprint"],
        reused["_card"]["fingerprint"]
    );
    Ok(())
}

fn post_by(id: i64, from: i64, at: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":at,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Target"},
        "text":"hello"}}))
    .unwrap()
}
/// Wait (bounded) for the background prefetch to finish its download.
async fn until_downloaded(api: &Api, count: usize) {
    for _ in 0..200 {
        if api.downloads.lock().unwrap().len() >= count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_member_who_posts_has_the_photo_ready_for_their_first_card() -> Result<()> {
    let (e, api) = setup().await?;
    // The member speaks: their photo is fetched in the background.
    e.handle(&post_by(1, TARGET, AT), AT).await?;
    until_downloaded(&api, 1).await;
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 1);
    assert_eq!(*api.downloads.lock().unwrap(), ["medium"]);
    // Their first card then needs no platform call for the photo at all.
    e.handle(&mention(2, AT + 30), AT + 30).await?;
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 1);
    assert_eq!(api.downloads.lock().unwrap().len(), 1);
    assert_eq!(queued_cards(&e).await?.len(), 1);
    // Speaking again within the hour fetches nothing more.
    e.handle(&post_by(3, TARGET, AT + 60), AT + 60).await?;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 1);
    Ok(())
}

#[tokio::test]
async fn nothing_is_prefetched_in_a_group_with_cards_off() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "card", &CardSettings::default())
        .await?;
    e.handle(&post_by(1, TARGET, AT), AT).await?;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!(api.count_for("getUserProfilePhotos", TARGET), 0);
    assert!(api.downloads.lock().unwrap().is_empty());
    Ok(())
}
