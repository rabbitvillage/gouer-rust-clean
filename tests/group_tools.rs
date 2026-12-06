//! New features approved 09-26 (batch three): 群組命令 (the group's command
//! menu and alias words), 導入配置 (copy another group's settings) and 群組標籤
//! (an administrator's own labels), after reference screenshots 01.13.52,
//! 01.15.01 and 01.14.50.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        cards::{self, CardSettings},
        engine::Engine,
        groupcmds::{self, GroupCommands},
    },
    db::Database,
    engagement::points,
    model::{Effect, Update},
    moderation::rules,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const BOT: i64 = 99;
/// An administrator who may delete messages but not restrict members.
const ADMIN: i64 = 5;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// Groups where the bot is an administrator without the delete right.
    no_delete: Mutex<Vec<i64>>,
}
impl Api {
    fn last(&self, method: &str) -> Option<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, body)| body.clone())
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(ADMIN) => json!({"status":"administrator","user":{"id":ADMIN},
                    "can_delete_messages":true,"can_restrict_members":false,
                    "can_invite_users":true,"can_pin_messages":true}),
                Some(BOT) if self.no_delete.lock().unwrap().contains(&chat) => {
                    json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":false,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true})
                }
                Some(BOT) => json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => {
                let id = body["chat_id"].as_i64().unwrap_or(CHAT);
                json!({"id":id,"type":"supergroup",
                    "title":if id == CHAT { "甲群" } else { "乙群" },
                    "permissions":{"can_send_messages":true}})
            }
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":body["chat_id"]}}),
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
    // The administrator ADMIN manages both groups: on the bot's 授權名單.
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, 0).await?;
    e.bind(OTHER, OWNER).await?;
    // The owner reads Simplified Chinese.
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn click(id: i64, data: &str) -> Update {
    click_as(id, OWNER, data)
}
fn click_as(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
/// The owner typing in their private chat (an open input takes it).
fn typed(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"is_bot":false,"first_name":"O"},
        "text":text}}))
    .unwrap()
}
fn group_post(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"甲群"},
        "from":{"id":from,"is_bot":false,"first_name":"Bob"},"text":text}}))
    .unwrap()
}
/// The page a click lands on (in place or new).
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .rev()
        .find(|x| {
            x.body.get("reply_markup").is_some()
                && matches!(x.method.as_str(), "sendMessage" | "editMessageText")
        })
        .expect("a page")
}
fn page_text(effects: &[Effect]) -> String {
    screen(effects).body["text"].as_str().unwrap().to_owned()
}
fn page_buttons(effects: &[Effect]) -> String {
    screen(effects).body["reply_markup"].to_string()
}

#[tokio::test]
async fn the_menu_shows_the_ticked_commands_and_an_alias_works_as_its_command() -> Result<()> {
    let (e, api) = setup().await?;
    let page = e.handle(&click(1, &format!("gc:{CHAT}")), AT).await?;
    assert!(page_text(&page).contains("更新菜单"));
    let buttons = page_buttons(&page);
    assert!(buttons.contains("✅ stats") && buttons.contains(&format!("gc:{CHAT}:a:stats")));
    // start and help take no alias, as on the reference page.
    assert!(!buttons.contains(&format!("gc:{CHAT}:a:help")));
    // Opening the page changes nothing on the platform.
    assert!(api.last("setMyCommands").is_none());
    // Leave /reaction out, then publish: the group's own menu.
    let page = e
        .handle(&click(2, &format!("gc:{CHAT}:t:reaction")), AT)
        .await?;
    assert!(page_buttons(&page).contains("❌ reaction"));
    e.handle(&click(3, &format!("gc:{CHAT}:u")), AT).await?;
    let menu = api.last("setMyCommands").expect("menu published");
    assert_eq!(menu["scope"], json!({"type":"chat","chat_id":CHAT}));
    let commands = menu["commands"].as_array().unwrap();
    assert_eq!(commands.len(), groupcmds::COMMANDS.len() - 1);
    assert!(commands.iter().all(|c| c["command"] != "reaction"));
    assert!(
        commands
            .iter()
            .any(|c| c["command"] == "stats" && c["description"] == "今日发言排名")
    );
    // An alias: 「统计」 now works as /stats in the group.
    e.handle(&click(4, &format!("gc:{CHAT}:a:stats")), AT)
        .await?;
    let page = e.handle(&typed(5, "统计"), AT).await?;
    assert!(
        page_text(&page).contains("统计 → /stats"),
        "{}",
        page_text(&page)
    );
    let effects = e.handle(&group_post(6, MEMBER, "统计"), AT).await?;
    let replies: Vec<&str> = effects
        .iter()
        .filter(|x| x.method == "sendMessage")
        .filter_map(|x| x.body["text"].as_str())
        .collect();
    assert!(
        replies.iter().any(|t| t.contains("今日發言排名")),
        "{replies:?}"
    );
    // Handled like the command: the member's message goes too.
    assert!(effects.iter().any(|x| x.method == "deleteMessage"));
    // One word per command, and a word serves one command only.
    e.handle(&click(7, &format!("gc:{CHAT}:a:stat")), AT)
        .await?;
    assert!(e.handle(&typed(8, "统计"), AT).await.is_err());
    assert!(e.handle(&typed(9, "两 个词"), AT).await.is_err());
    // Clearing it restores plain chat.
    e.handle(&click(10, &format!("gc:{CHAT}:x:stats")), AT)
        .await?;
    let stored: GroupCommands = e.db.settings(&e.scope(CHAT), groupcmds::MODULE).await?;
    assert!(stored.aliases.is_empty());
    // Nothing ticked: the group's menu falls back to the bot's default.
    let mut all = stored;
    all.hidden = groupcmds::COMMANDS
        .iter()
        .map(|(c, _, _)| (*c).to_owned())
        .collect();
    e.db.put_settings(&e.scope(CHAT), groupcmds::MODULE, &all)
        .await?;
    e.handle(&click(11, &format!("gc:{CHAT}:u")), AT).await?;
    assert_eq!(
        api.last("deleteMyCommands").expect("menu removed")["scope"]["chat_id"],
        CHAT
    );
    Ok(())
}

/// The page's toast or alert (the acknowledgement that carries text).
fn answer(effects: &[Effect]) -> Value {
    effects
        .iter()
        .find(|x| x.method == "answerCallbackQuery" && x.body.get("text").is_some())
        .map(|x| x.body.clone())
        .expect("an answer with text")
}
/// Import OTHER's settings into CHAT: open, confirm, import. Returns the
/// confirmation page's text and the effects of the import.
async fn import(e: &Engine, id: i64) -> Result<(String, Vec<Effect>)> {
    let confirm = e
        .handle(&click(id, &format!("imp:{CHAT}:{OTHER}")), AT)
        .await?;
    let done = e
        .handle(&click(id + 1, &format!("imp:{CHAT}:{OTHER}:yes")), AT)
        .await?;
    Ok((page_text(&confirm), done))
}
async fn setting_rows(e: &Engine, chat: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM settings WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .fetch_one(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn import_copies_what_the_source_set_and_leaves_the_rest() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(&source, "spam", &json!({"enabled":true,"links":true}))
        .await?;
    e.db.put_settings(&source, "keywords", &json!([])).await?;
    e.db.put_settings(&source, "announcements", &json!([{"id":"from-source"}]))
        .await?;
    e.db.put_settings(&source, "permission", &json!({"mode":"owner"}))
        .await?;
    // The target's own: a module the source never set, its schedule, access
    // and a member's points.
    e.db.put_settings(&target, "night", &json!({"enabled":true}))
        .await?;
    e.db.put_settings(&target, "announcements", &json!([{"id":"own"}]))
        .await?;
    e.db.put_settings(&target, "permission", &json!({"mode":"all"}))
        .await?;
    points::adjust(&e.db, &target, MEMBER, 30, "gift", "manual").await?;
    let page = e.handle(&click(1, &format!("imp:{CHAT}")), AT).await?;
    let text = page_text(&page);
    assert!(text.contains("不影响用户积分余额和已有抽奖活动"), "{text}");
    assert!(
        text.contains("本群清理白名单、加白/移白关键词与开门设置保留；来源群没设置过的项目不变"),
        "{text}"
    );
    let buttons = page_buttons(&page);
    assert!(buttons.contains(&format!("imp:{CHAT}:{OTHER}")) && buttons.contains("乙群"));
    assert!(!buttons.contains(&format!("imp:{CHAT}:{CHAT}")));
    // Asked first; nothing changes until confirmed.
    let confirm = e
        .handle(&click(2, &format!("imp:{CHAT}:{OTHER}")), AT)
        .await?;
    assert!(page_buttons(&confirm).contains(&format!("imp:{CHAT}:{OTHER}:yes")));
    assert!(page_text(&confirm).contains("来源群没设置过的项目不变"));
    let spam: Value = e.db.settings(&target, "spam").await?;
    assert_ne!(spam["enabled"], true);
    e.handle(&click(3, &format!("imp:{CHAT}:{OTHER}:yes")), AT)
        .await?;
    let spam: Value = e.db.settings(&target, "spam").await?;
    assert_eq!(spam["enabled"], true);
    // What the source never set stays as this group had it (09-28: it used
    // to go back to its defaults).
    let night: Value = e.db.settings(&target, "night").await?;
    assert_eq!(night["enabled"], true, "{night}");
    // Schedules, access control and points stay.
    let own: Value = e.db.settings(&target, "announcements").await?;
    assert_eq!(own[0]["id"], "own");
    let access: Value = e.db.settings(&target, "permission").await?;
    assert_eq!(access["mode"], "all");
    assert_eq!(points::balance(&e.db, &target, MEMBER).await?, 30);
    let audited: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='settings_imported'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(audited.len(), 1);
    let audit: Value = serde_json::from_str(&audited[0])?;
    assert_eq!(audit["from"], OTHER);
    assert_eq!(audit["names"], json!(["keywords", "spam"]));
    assert_eq!(audit["modules"], 2);
    // No cleanup or link blocking came over: nothing of this group's was kept back.
    assert_eq!(audit["kept"], json!([]));
    Ok(())
}

/// A flat picture of the new layouts' size, as PNG.
fn art_png(shade: u8) -> Vec<u8> {
    let art = image::RgbaImage::from_pixel(1280, 650, image::Rgba([shade, shade, shade, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    art.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

#[tokio::test]
async fn import_copies_card_settings_and_art_but_not_the_lists() -> Result<()> {
    // 09-28: a group's card layouts and artwork come with 导入配置; its 尊贵
    // list and titles, and (1.1) its 名片呼叫名單, are each group's own and
    // stay.
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(
        &source,
        "card",
        &json!({"enabled":true,"style_normal":"terminal","style_vip":"gold_ring","trigger_users":[MEMBER]}),
    )
    .await?;
    e.db.put_settings(&target, "card", &json!({"trigger_users":[43]}))
        .await?;
    cards::put_art(&e.db, &source, "gold_ring", "background", &art_png(40), AT).await?;
    cards::put_art(&e.db, &target, "gold_ring", "background", &art_png(90), AT).await?;
    cards::put_art(&e.db, &target, "glass", "background", &art_png(90), AT).await?;
    cards::set_title(&e.db, &source, MEMBER, "店长", OWNER, AT).await?;
    cards::set_title(&e.db, &target, 43, "老顾客", OWNER, AT).await?;
    let page = e.handle(&click(1, &format!("imp:{CHAT}")), AT).await?;
    assert!(
        page_text(&page).contains("含名片版式与素材，不含名片的呼叫名单、尊贵名单与头衔"),
        "{}",
        page_text(&page)
    );
    let (confirm, _) = import(&e, 2).await?;
    assert!(
        confirm.contains("含名片版式与素材，不含名片的呼叫名单、尊贵名单与头衔"),
        "{confirm}"
    );
    let card: CardSettings = e.db.settings(&target, "card").await?;
    assert_eq!(
        (
            card.enabled,
            card.style_normal.as_str(),
            card.style_vip.as_str()
        ),
        (true, "terminal", "gold_ring")
    );
    // This group's callers stay (1.1).
    assert_eq!(card.trigger_users, vec![43]);
    // The source's artwork replaces this group's for the same layout and
    // kind; what the source never uploaded (a glass background) stays as this
    // group had it, as the page says (09-28 review: it used to be deleted).
    let ring = cards::art(&e.db, &source, "gold_ring").await?.background;
    assert!(ring.is_some());
    assert_eq!(
        cards::art(&e.db, &target, "gold_ring").await?.background,
        ring
    );
    assert!(
        cards::art(&e.db, &target, "glass")
            .await?
            .background
            .is_some()
    );
    assert!(
        cards::art(&e.db, &source, "gold_ring")
            .await?
            .background
            .is_some()
    );
    // Titles stay where they were set.
    assert!(cards::title(&e.db, &target, MEMBER).await?.is_none());
    assert_eq!(
        cards::title(&e.db, &target, 43).await?.as_deref(),
        Some("老顾客")
    );
    assert_eq!(
        cards::title(&e.db, &source, MEMBER).await?.as_deref(),
        Some("店长")
    );
    // A source with card settings but no artwork leaves this group's
    // artwork alone.
    cards::remove_art(&e.db, &source, "gold_ring", "background").await?;
    import(&e, 4).await?;
    let own = cards::art(&e.db, &target, "gold_ring").await?.background;
    assert_eq!(own, ring);
    assert!(
        cards::art(&e.db, &target, "glass")
            .await?
            .background
            .is_some()
    );
    // Nor does a source that never set cards.
    sqlx::query(
        &e.db
            .sql("DELETE FROM settings WHERE tenant=? AND chat_id=? AND module='card'"),
    )
    .bind(&e.tenant)
    .bind(OTHER)
    .execute(&e.db.pool)
    .await?;
    e.db.put_settings(&source, "spam", &json!({"enabled":false}))
        .await?;
    import(&e, 6).await?;
    assert_eq!(
        cards::art(&e.db, &target, "gold_ring").await?.background,
        own
    );
    assert!(
        cards::art(&e.db, &target, "glass")
            .await?
            .background
            .is_some()
    );
    assert_eq!(
        e.db.settings::<CardSettings>(&target, "card")
            .await?
            .style_vip,
        "gold_ring"
    );
    Ok(())
}

#[tokio::test]
async fn import_keeps_the_target_whitelist_and_its_words() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(
        &source,
        "cleanup",
        &json!({"photos":true,"after":5,"whitelist":[7],"whitelist_word":"白","unwhitelist_word":"黑"}),
    )
    .await?;
    e.db.put_settings(
        &target,
        "cleanup",
        &json!({"links":true,"whitelist":[42],"whitelist_word":"加白"}),
    )
    .await?;
    import(&e, 10).await?;
    let cleanup: rules::CleanupSettings = e.db.settings(&target, "cleanup").await?;
    // The switches and the delay come from the source …
    assert!(cleanup.photos && !cleanup.links);
    assert_eq!(cleanup.after, 5);
    // … the whitelist and its words stay this group's (a word it never set
    // is the default, not the source's).
    assert_eq!(cleanup.whitelist, vec![42]);
    assert_eq!(cleanup.whitelist_word, "加白");
    assert_eq!(cleanup.unwhitelist_word, "移白");
    let audited: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='settings_imported'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let audit: Value = serde_json::from_str(&audited)?;
    assert_eq!(
        audit["kept"],
        json!([
            "cleanup.whitelist",
            "cleanup.whitelist_word",
            "cleanup.unwhitelist_word",
            // …and the rules the list passes its members by (10-10): they
            // say what this group's own list means.
            "cleanup.exempt_cleanup",
            "cleanup.exempt_reactions",
            "cleanup.exempt_closed",
            "cleanup.exempt_words",
            "cleanup.exempt_spam",
            "cleanup.exempt_speak",
            "cleanup.exempt_nsfw",
            "cleanup.exempt_ai"
        ])
    );
    // A group without cleanup of its own gets the defaults, not the source's list.
    sqlx::query(
        &e.db
            .sql("DELETE FROM settings WHERE tenant=? AND chat_id=? AND module='cleanup'"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    import(&e, 20).await?;
    let cleanup: rules::CleanupSettings = e.db.settings(&target, "cleanup").await?;
    assert!(cleanup.photos);
    assert!(cleanup.whitelist.is_empty());
    assert_eq!(cleanup.whitelist_word, "加白");
    assert_eq!(cleanup.unwhitelist_word, "移白");
    Ok(())
}

#[tokio::test]
async fn import_does_not_carry_the_source_open_door() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(
        &source,
        "linkblock",
        &json!({"enabled":true,"open_until":AT + 600}),
    )
    .await?;
    import(&e, 30).await?;
    let block: rules::LinkBlockSettings = e.db.settings(&target, "linkblock").await?;
    assert!(block.enabled);
    assert_eq!(block.open_until, 0);
    // A door this group opened itself stays open.
    e.db.put_settings(
        &target,
        "linkblock",
        &json!({"enabled":false,"open_until":AT + 60}),
    )
    .await?;
    import(&e, 40).await?;
    let block: rules::LinkBlockSettings = e.db.settings(&target, "linkblock").await?;
    assert!(block.enabled);
    assert_eq!(block.open_until, AT + 60);
    Ok(())
}

#[tokio::test]
async fn import_keeps_the_target_door_settings() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    // Only the owner decides who opens the door and with which word (09-28);
    // an administrator importing another group's settings cannot change that.
    e.db.put_settings(
        &source,
        "linkblock",
        &json!({"enabled":true,"door_who":"control","open_word":"芝麻开门","close_word":"芝麻关门","open_minutes":30}),
    )
    .await?;
    e.db.put_settings(
        &target,
        "linkblock",
        &json!({"door_who":"owner","open_word":"","close_word":"收工"}),
    )
    .await?;
    e.handle(&click_as(60, ADMIN, &format!("imp:{CHAT}:{OTHER}")), AT)
        .await?;
    e.handle(&click_as(61, ADMIN, &format!("imp:{CHAT}:{OTHER}:yes")), AT)
        .await?;
    let block: rules::LinkBlockSettings = e.db.settings(&target, "linkblock").await?;
    // The rest comes from the source …
    assert!(block.enabled);
    assert_eq!(block.open_minutes, 30);
    // … the door settings stay this group's (its door stays off), both
    // words as a pair, so the source's close word never meets this open word.
    assert_eq!(
        (
            block.door_who.as_str(),
            block.open_word.as_str(),
            block.close_word.as_str()
        ),
        ("owner", "", "收工")
    );
    let audited: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='settings_imported'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    let audit: Value = serde_json::from_str(&audited)?;
    assert_eq!(
        audit["kept"],
        json!([
            "linkblock.open_until",
            "linkblock.door_who",
            "linkblock.open_word",
            "linkblock.close_word"
        ])
    );
    // A source whose close word is this group's open word (in the other
    // script): the pair stays valid, the door still opens.
    e.db.put_settings(
        &target,
        "linkblock",
        &json!({"enabled":true,"open_word":"开放","close_word":"关门"}),
    )
    .await?;
    e.db.put_settings(
        &source,
        "linkblock",
        &json!({"enabled":true,"open_word":"放行","close_word":"開放"}),
    )
    .await?;
    import(&e, 70).await?;
    let block: rules::LinkBlockSettings = e.db.settings(&target, "linkblock").await?;
    assert_eq!(
        (block.open_word.as_str(), block.close_word.as_str()),
        ("开放", "关门")
    );
    assert_eq!(block.door("开放"), Some(rules::Door::Open(600)));
    // A group without door settings of its own gets the defaults, not the source's.
    sqlx::query(
        &e.db
            .sql("DELETE FROM settings WHERE tenant=? AND chat_id=? AND module='linkblock'"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    import(&e, 62).await?;
    let block: rules::LinkBlockSettings = e.db.settings(&target, "linkblock").await?;
    assert_eq!(
        (
            block.door_who.as_str(),
            block.open_word.as_str(),
            block.close_word.as_str()
        ),
        ("owner", "开门", "关门")
    );
    Ok(())
}

#[tokio::test]
async fn import_leaves_what_the_source_never_set() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    let cleanup = json!({"links":true,"whitelist":[42]});
    let night = json!({"enabled":true,"start":"01:00"});
    e.db.put_settings(&target, "cleanup", &cleanup).await?;
    e.db.put_settings(&target, "night", &night).await?;
    e.db.put_settings(&source, "spam", &json!({"enabled":true}))
        .await?;
    let before = setting_rows(&e, CHAT).await?;
    import(&e, 50).await?;
    let now: Value = e.db.settings(&target, "cleanup").await?;
    assert_eq!(now, cleanup);
    let now: Value = e.db.settings(&target, "night").await?;
    assert_eq!(now, night);
    assert_eq!(setting_rows(&e, CHAT).await?, before + 1);
    let spam: Value = e.db.settings(&target, "spam").await?;
    assert_eq!(spam["enabled"], true);
    Ok(())
}

#[tokio::test]
async fn import_warns_when_the_bot_cannot_delete_messages_here() -> Result<()> {
    let (e, api) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(&source, "cleanup", &json!({"photos":true}))
        .await?;
    e.db.put_settings(&source, "night", &json!({"enabled":true}))
        .await?;
    // The bot has the right here: no warning, a plain toast.
    let (text, done) = import(&e, 60).await?;
    assert!(!text.contains("权限，导入后"), "{text}");
    let toast = answer(&done);
    assert_eq!(toast["text"], "已导入 2 项设置。");
    assert!(toast.get("show_alert").is_none());
    // Without it, the confirmation says which parts will sit idle …
    api.no_delete.lock().unwrap().push(CHAT);
    let (text, done) = import(&e, 70).await?;
    assert!(text.contains("没有「删除消息」权限"), "{text}");
    assert!(text.contains("媒体与链接清理"), "{text}");
    // Night mode needs no delete right.
    assert!(!text.contains("夜间"), "{text}");
    // … and the import goes ahead, with an alert.
    let cleanup: rules::CleanupSettings = e.db.settings(&target, "cleanup").await?;
    assert!(cleanup.photos);
    let alert = answer(&done);
    assert_eq!(alert["show_alert"], true);
    let alert = alert["text"].as_str().unwrap();
    assert!(
        alert.contains("暂不生效") && alert.contains("媒体与链接清理"),
        "{alert}"
    );
    assert!(alert.chars().count() <= 200, "{alert}");
    // The confirmed import answers from its handler (a click can be answered
    // once): the runtime does not acknowledge it early, as it does the pages.
    let early =
        |data: &str| gouer::bot::ui::early_ack(click(1, data).callback_query.as_ref().unwrap());
    assert!(!early(&format!("imp:{CHAT}:{OTHER}:yes")));
    assert!(early(&format!("imp:{CHAT}:{OTHER}")));
    assert!(early(&format!("imp:{CHAT}")));
    Ok(())
}

#[tokio::test]
async fn import_keeps_ai_review_off_without_the_ai_service() -> Result<()> {
    let (e, api) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(
        &source,
        "ai",
        &json!({"enabled":true,"delete_score":70,"notice":true}),
    )
    .await?;
    // The owners' AI service is not filled in or switched on.
    assert!(!e.ai.ready(&e.db, &e.tenant).await?);
    api.no_delete.lock().unwrap().push(CHAT);
    let (text, _) = import(&e, 80).await?;
    let ai: Value = e.db.settings(&target, "ai").await?;
    assert_ne!(ai["enabled"], true, "{ai}");
    // The rest of the module comes over.
    assert_eq!(ai["delete_score"], 70);
    assert_eq!(ai["notice"], true);
    // AI review stays off, so the missing delete right leaves nothing idle.
    assert!(!text.contains("权限，导入后"), "{text}");
    // A group that had it on keeps its own switch.
    e.db.put_settings(&target, "ai", &json!({"enabled":true,"delete_score":60}))
        .await?;
    import(&e, 90).await?;
    let ai: Value = e.db.settings(&target, "ai").await?;
    assert_eq!(ai["enabled"], true);
    assert_eq!(ai["delete_score"], 70);
    // The pure rule: with the service up, the source's switch comes over.
    let service = gouer::moderation::ai::ServiceConfig {
        enabled: true,
        key: "sealed".into(),
        ..Default::default()
    };
    let body = json!({"enabled":true});
    assert_eq!(
        groupcmds::imported("ai", &body, None, &service)?["enabled"],
        true
    );
    assert_eq!(
        groupcmds::imported("ai", &body, None, &Default::default())?["enabled"],
        false
    );
    Ok(())
}

/// AI 助手 (09-28) chats on the owners' service: while it cannot chat
/// (switched off, no chat model, or a daily limit of 0) an import leaves the
/// target's own switch, and brings the rest.
#[tokio::test]
async fn import_keeps_the_assistant_off_without_ai_chat() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    e.db.put_settings(
        &source,
        "aichat",
        &json!({"enabled":true,"user_limit":5,"fortune":true}),
    )
    .await?;
    assert!(!e.ai.chat_ready(&e.db, &e.tenant).await?);
    import(&e, 80).await?;
    let chat: Value = e.db.settings(&target, "aichat").await?;
    assert_ne!(chat["enabled"], true, "{chat}");
    assert_eq!(chat["user_limit"], 5);
    assert_eq!(chat["fortune"], true);
    // The pure rule: AI review may come over on a service that cannot chat,
    // the assistant only on one that can.
    let ready = gouer::moderation::ai::ServiceConfig {
        enabled: true,
        key: "sealed".into(),
        ..Default::default()
    };
    let no_model = gouer::moderation::ai::ServiceConfig {
        chat_model: String::new(),
        ..ready.clone()
    };
    let no_limit = gouer::moderation::ai::ServiceConfig {
        chat_daily_limit: 0,
        ..ready.clone()
    };
    let body = json!({"enabled":true});
    assert_eq!(
        groupcmds::imported("aichat", &body, None, &ready)?["enabled"],
        true
    );
    for service in [&no_model, &no_limit] {
        assert_eq!(
            groupcmds::imported("aichat", &body, None, service)?["enabled"],
            false
        );
        assert_eq!(
            groupcmds::imported("ai", &body, None, service)?["enabled"],
            true
        );
        // A target that had it on keeps its own switch.
        assert_eq!(
            groupcmds::imported("aichat", &body, Some(&json!({"enabled":true})), service)?["enabled"],
            true
        );
    }
    Ok(())
}

/// 1.1: whoever may operate the bot imports with its rights, whatever their
/// own (review 09-28 asked the operator's own rights, the pages' way then).
/// An administrator the owner did not list imports nothing.
#[tokio::test]
async fn a_listed_administrator_imports_with_the_bots_rights() -> Result<()> {
    let (e, _) = setup().await?;
    let (target, source) = (e.scope(CHAT), e.scope(OTHER));
    let admin: gouer::model::User =
        serde_json::from_value(json!({"id":ADMIN,"is_bot":false,"first_name":"A"}))?;
    e.db.save_user(&e.tenant, &admin).await?;
    e.db.set_preferences(&e.tenant, ADMIN, "zh-CN", "Asia/Shanghai")
        .await?;
    e.db.put_settings(
        &source,
        "spam",
        &json!({"enabled":true,"links":true,"penalty":"ban"}),
    )
    .await?;
    e.db.put_settings(&source, "keywords", &json!([])).await?;
    e.db.put_settings(&source, "night", &json!({"enabled":true,"start":"01:00"}))
        .await?;
    let as_admin = |id: i64, data: String| {
        let e = &e;
        async move { e.handle(&click_as(id, ADMIN, &data), AT).await }
    };
    // Not listed: nothing opens, nothing is imported.
    gouer::bot::operators::remove(&e.db, &e.tenant, ADMIN).await?;
    assert!(
        as_admin(100, format!("imp:{CHAT}:{OTHER}:yes"))
            .await
            .is_err()
    );
    assert_eq!(setting_rows(&e, CHAT).await?, 0);
    // Listed by the owner (on both groups, to offer the source): the
    // administrator, who may not restrict members, imports what bans.
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, AT).await?;
    as_admin(101, format!("imp:{CHAT}:{OTHER}")).await?;
    let done = as_admin(102, format!("imp:{CHAT}:{OTHER}:yes")).await?;
    assert_eq!(answer(&done)["text"], "已导入 3 项设置。");
    let spam: Value = e.db.settings(&target, "spam").await?;
    assert_eq!(
        (&spam["enabled"], &spam["penalty"]),
        (&json!(true), &json!("ban"))
    );
    let night: Value = e.db.settings(&target, "night").await?;
    assert_eq!(night["start"], "01:00");
    Ok(())
}

#[test]
fn only_modules_that_delete_need_the_delete_right() {
    use groupcmds::needs_delete;
    assert!(needs_delete("cleanup", &json!({"links":true})));
    assert!(!needs_delete(
        "cleanup",
        &json!({"after":5,"whitelist":[1]})
    ));
    // A cleanup master switch, once there is one, turns the rest off.
    assert!(!needs_delete(
        "cleanup",
        &json!({"enabled":false,"links":true})
    ));
    for module in ["linkblock", "spam", "words", "speak", "ai"] {
        assert!(needs_delete(module, &json!({"enabled":true})), "{module}");
        assert!(!needs_delete(module, &json!({"enabled":false})), "{module}");
    }
    assert!(needs_delete("delete", &json!({"service":true})));
    assert!(needs_delete("delete", &json!({"join":true})));
    assert!(needs_delete("delete", &json!({"media_after":30})));
    assert!(!needs_delete(
        "delete",
        &json!({"join":false,"media_after":0})
    ));
    assert!(!needs_delete("night", &json!({"enabled":true})));
}

#[tokio::test]
async fn tags_sort_an_administrators_groups() -> Result<()> {
    let (e, _) = setup().await?;
    // The group list leads to 我的標籤, empty at first.
    let list = e.handle(&click(1, "groups:0"), AT).await?;
    assert!(page_buttons(&list).contains("tags:0"));
    let page = e.handle(&click(2, "tags:0"), AT).await?;
    assert!(page_text(&page).contains("还没有标签"));
    // A new tag from the list …
    e.handle(&click(3, "tagnew:0"), AT).await?;
    let page = e.handle(&typed(4, "客户群"), AT).await?;
    assert!(page_buttons(&page).contains("🏷 客户群 (0)"));
    // … put on a group from its panel.
    let page = e.handle(&click(5, &format!("tag:{CHAT}")), AT).await?;
    assert!(page_buttons(&page).contains("❌ 客户群"));
    let page = e.handle(&click(6, &format!("tag:{CHAT}:1")), AT).await?;
    assert!(page_buttons(&page).contains("✅ 客户群"));
    let panel = e.handle(&click(7, &format!("manage:{CHAT}")), AT).await?;
    assert!(
        page_text(&panel).contains("🏷 标签: 客户群"),
        "{}",
        page_text(&panel)
    );
    let buttons = page_buttons(&panel);
    for entry in [
        format!("gc:{CHAT}"),
        format!("imp:{CHAT}"),
        format!("tag:{CHAT}"),
    ] {
        assert!(buttons.contains(&entry), "{entry}");
    }
    // The tag lists its groups.
    let page = e.handle(&click(8, "tagv:1"), AT).await?;
    assert!(page_buttons(&page).contains(&format!("manage:{CHAT}")));
    assert!(!page_buttons(&page).contains(&format!("manage:{OTHER}")));
    // A new tag straight from a group's page carries that group.
    e.handle(&click(9, &format!("tagnew:{OTHER}")), AT).await?;
    let page = e.handle(&typed(10, "测试"), AT).await?;
    assert!(page_buttons(&page).contains("✅ 测试"));
    // Names are unique and short.
    e.handle(&click(11, "tagnew:0"), AT).await?;
    assert!(e.handle(&typed(12, "客户群"), AT).await.is_err());
    assert!(
        groupcmds::create_tag(
            &e.db,
            &e.tenant,
            OWNER,
            "一二三四五六七八九十一二三四五六七",
            AT
        )
        .await
        .is_err()
    );
    // Deleting asks first and leaves the groups as they are.
    let confirm = e.handle(&click(13, "tagdel:1"), AT).await?;
    assert!(page_buttons(&confirm).contains("tagdel:1:yes"));
    e.handle(&click(14, "tagdel:1:yes"), AT).await?;
    let panel = e.handle(&click(15, &format!("manage:{CHAT}")), AT).await?;
    assert!(page_text(&panel).contains("🏷 标签: 未设置"));
    // Tags belong to the administrator who made them.
    assert!(groupcmds::tags(&e.db, &e.tenant, MEMBER).await?.is_empty());
    Ok(())
}
