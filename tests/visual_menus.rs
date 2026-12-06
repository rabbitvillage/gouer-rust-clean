use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings, ui,
    },
    db::Database,
    model::{Effect, Update},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
#[derive(Default)]
struct Api {
    member: Mutex<Option<Value>>,
    kind: Mutex<Option<String>>,
    calls: Mutex<Vec<String>>,
    requests: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls.lock().unwrap().push(method.into());
        self.requests
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChat" => {
                json!({"id":body["chat_id"],"type":self.kind.lock().unwrap().as_deref().unwrap_or("supergroup"),"title":"兔測 <A&B>","description":"A <tag>"})
            }
            "getChatMember" if body["user_id"] == 2 => self
                .member
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(json!({"status":"creator","user":{"id":2,"first_name":"Admin"}})),
            "getChatMember" if body["user_id"] == 7 => {
                json!({"status":"member","user":{"id":7,"first_name":"Member"}})
            }
            "getChatMember" => {
                json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
            }
            "getChatMemberCount" => json!(12),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":2}}]),
            "editMessageText" => {
                json!({"message_id":body["message_id"],"date":AT,"chat":{"id":body["chat_id"]}})
            }
            "answerCallbackQuery" => json!(true),
            "sendMessage" => json!({"message_id":50,"date":AT}),
            "deleteMessage" | "deleteMessages" => json!(true),
            _ => panic!("unexpected network call: {method}"),
        })
    }
    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        _: Value,
    ) -> Result<Value, ApiError> {
        panic!("no upload")
    }
}
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "1") });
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
    // The administrator 2 manages the group: on its 授權名單 (1.1).
    gouer::bot::operators::add(&e.db, &e.tenant, 2, 1, 0).await?;
    e.bind(CHAT, 2).await?;
    Ok((e, api))
}
/// The group's points on: its members' buttons answer only then (09-29 R63).
async fn points_on(e: &Engine) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &gouer::engagement::points::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await
}
fn callback(data: &str) -> Update {
    serde_json::from_value(json!({"update_id":1,"callback_query":{"id":"cb","data":data,"from":{"id":2,"first_name":"Admin"},"message":{"message_id":11,"date":AT,"chat":{"id":2,"type":"private"},"from":{"id":99,"is_bot":true},"text":"Previous menu"}}})).unwrap()
}
fn input(text: &str) -> Update {
    serde_json::from_value(json!({"update_id":2,"message":{"message_id":2,"date":AT,"chat":{"id":2,"type":"private"},"from":{"id":2,"first_name":"Admin"},"text":text}})).unwrap()
}
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .find(|e| e.body.get("reply_markup").is_some())
        .unwrap()
}
/// The page a click produced: among the effects, or already sent in place by
/// the handler (a setting change is shown before it is stored, D7).
fn page_after(effects: &[Effect], api: &Api) -> Effect {
    if let Some(page) = effects
        .iter()
        .find(|e| e.body.get("reply_markup").is_some())
    {
        return page.clone();
    }
    let (method, body) = api
        .requests
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(m, b)| m == "editMessageText" && b.get("reply_markup").is_some())
        .cloned()
        .expect("a page in the effects or sent in place");
    Effect::new(&method, body)
}
fn buttons(effect: &Effect) -> Vec<&Value> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .collect()
}

#[tokio::test]
async fn dashboard_shows_live_state_escaped_title_and_working_feature_navigation() -> Result<()> {
    let (e, api) = setup().await?;
    let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
    let panel = screen(&effects);
    assert_eq!(panel.method, "editMessageText");
    assert_eq!(panel.body["message_id"], 11);
    let text = panel.body["text"].as_str().unwrap();
    assert!(text.contains("兔測 &lt;A&amp;B&gt;"));
    assert!(text.contains("已啟用"));
    // Cards were deferred until 09-25; the panel now carries the entry.
    assert!(panel.body.to_string().contains(&format!("m:{CHAT}:card")));
    // Reference layout: two columns except 入群審核, the scheduled posts and
    // cards rows and the closing return (AI 審核 shares its row with AI 助手,
    // 色情檢測 with 閃退屏蔽 and 反應測試 with 查詢功能 since 09-28); no label
    // may fall back to the missing-label mark.
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
        let rows = screen(&effects).body["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .clone();
        let singles: Vec<String> = rows
            .iter()
            .filter(|row| row.as_array().unwrap().len() == 1)
            .map(|row| row[0]["callback_data"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            singles,
            vec![
                format!("lib:ann:{CHAT}:0"),
                format!("m:{CHAT}:card"),
                "groups:0:back".to_owned()
            ],
            "{language}"
        );
        assert!(
            rows.iter().all(|row| row.as_array().unwrap().len() <= 2),
            "{language}"
        );
        // AI 審核 | AI 助手.
        let ai = format!("m:{CHAT}:ai");
        let row = rows
            .iter()
            .map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b["callback_data"].as_str().unwrap_or_default().to_owned())
                    .collect::<Vec<_>>()
            })
            .find(|row| row.contains(&ai))
            .unwrap();
        assert_eq!(row, [ai.clone(), format!("m:{CHAT}:aichat")], "{language}");
        assert!(
            !screen(&effects).body.to_string().contains('…'),
            "missing label in {language}"
        );
    }
    e.db.set_preferences(&e.tenant, 2, "zh-TW", "Asia/Taipei")
        .await?;
    for button in buttons(panel) {
        let data = button["callback_data"].as_str().unwrap();
        assert!(data.len() <= 64);
        e.handle(&callback(data), AT).await?;
    }
    e.handle(&callback(&format!("s:{CHAT}:spam:enabled:true")), AT)
        .await?;
    // The page states the switch in its text and ticks the selected cell.
    let effects = e.handle(&callback(&format!("m:{CHAT}:spam")), AT).await?;
    let page = screen(&effects);
    assert!(page.body["text"].as_str().unwrap().contains("✅ 開啟"));
    assert!(buttons(page).iter().any(|b| {
        b["callback_data"] == format!("s:{CHAT}:spam:enabled:false")
            && !b["text"].as_str().unwrap().contains('✅')
    }));
    // Handlers only read, except the in-place preview edit of a setting change.
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|m| m.starts_with("get") || m == "editMessageText")
    );
    Ok(())
}
#[tokio::test]
async fn setting_pages_use_three_languages_and_real_edit_callbacks() -> Result<()> {
    let (e, api) = setup().await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        for module in settings::modules() {
            let effects = e
                .handle(&callback(&format!("m:{CHAT}:{}", module.key)), AT)
                .await?;
            let panel = screen(&effects);
            assert!(
                !panel.body.to_string().contains('…'),
                "missing label: {language}/{}",
                module.key
            );
            assert_eq!(panel.method, "editMessageText");
            // Controls sit on the page or on one of its sub-pages (更多, 懲罰…),
            // as switch cells (s), presets (p) or prompts (f).
            let mut controls: Vec<String> = buttons(panel)
                .iter()
                .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
                .collect();
            for sub in controls.clone() {
                if sub.starts_with(&format!("m:{CHAT}:{}:", module.key)) {
                    let effects = e.handle(&callback(&sub), AT).await?;
                    assert!(
                        !screen(&effects).body.to_string().contains('…'),
                        "missing label: {language}/{sub}"
                    );
                    controls.extend(
                        buttons(screen(&effects))
                            .iter()
                            .filter_map(|b| b["callback_data"].as_str().map(str::to_owned)),
                    );
                }
            }
            for control in &controls {
                assert!(control.len() <= 64, "{control}");
            }
            for field in module.fields {
                let target = format!(":{CHAT}:{}:{}", module.key, field.key);
                assert!(
                    controls.iter().any(|c| {
                        matches!(c.as_bytes().first(), Some(b'f' | b's' | b'p'))
                            && (c[1..] == target || c[1..].starts_with(&format!("{target}:")))
                    }),
                    "{language}/{}/{} has no control",
                    module.key,
                    field.key
                );
            }
        }
    }
    let effects = e
        .handle(&callback(&format!("s:{CHAT}:spam:penalty:mute")), AT)
        .await?;
    assert!(
        page_after(&effects, &api).body["text"]
            .as_str()
            .unwrap()
            .contains("Anti-spam")
    );
    let saved: Value = e.db.settings(&e.scope(CHAT), "spam").await?;
    assert_eq!(saved["penalty"], "mute");
    Ok(())
}
#[tokio::test]
async fn input_presets_cancel_and_list_clearing_update_the_actual_settings() -> Result<()> {
    let (e, _) = setup().await?;
    // The penalty sub-page (reference layout): warning-count presets and a
    // mute-length prompt; the prompt itself only returns.
    let effects = e
        .handle(&callback(&format!("m:{CHAT}:spam:pen")), AT)
        .await?;
    assert!(
        buttons(screen(&effects))
            .iter()
            .any(|b| b["callback_data"] == format!("p:{CHAT}:spam:warn_limit:3:pen"))
    );
    assert!(
        buttons(screen(&effects))
            .iter()
            .any(|b| b["callback_data"] == format!("f:{CHAT}:spam:mute_seconds:pen"))
    );
    let effects = e
        .handle(&callback(&format!("f:{CHAT}:spam:mute_seconds")), AT)
        .await?;
    assert!(
        buttons(screen(&effects))
            .iter()
            .any(|b| b["callback_data"] == format!("scancel:{CHAT}:spam"))
    );
    e.handle(&callback(&format!("p:{CHAT}:spam:mute_seconds:300")), AT)
        .await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    let saved: Value = e.db.settings(&e.scope(CHAT), "spam").await?;
    assert_eq!(saved["mute_seconds"], 300);
    e.handle(&callback(&format!("f:{CHAT}:words:words")), AT)
        .await?;
    e.handle(&input("one\ntwo"), AT).await?;
    e.handle(&callback(&format!("f:{CHAT}:words:words")), AT)
        .await?;
    e.handle(&callback(&format!("scancel:{CHAT}:words")), AT)
        .await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    let saved: Value = e.db.settings(&e.scope(CHAT), "words").await?;
    assert_eq!(saved["words"], json!(["one", "two"]));
    e.handle(&callback(&format!("f:{CHAT}:words:words")), AT)
        .await?;
    e.handle(&input("-"), AT).await?;
    let saved: Value = e.db.settings(&e.scope(CHAT), "words").await?;
    assert_eq!(saved["words"], json!([]));
    e.handle(&callback(&format!("f:{CHAT}:points:timezone")), AT)
        .await?;
    e.handle(
        &callback(&format!("p:{CHAT}:points:timezone:Asia/Tokyo")),
        AT,
    )
    .await?;
    let saved: Value = e.db.settings(&e.scope(CHAT), "points").await?;
    assert_eq!(saved["timezone"], "Asia/Tokyo");
    e.handle(&callback(&format!("f:{CHAT}:words:words")), AT)
        .await?;
    e.handle(&callback("home"), AT).await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    Ok(())
}
#[tokio::test]
async fn group_text_entry_prompts_privately_and_only_accepts_the_actor_in_private() -> Result<()> {
    let (e, _) = setup().await?;
    let mut update = callback(&format!("f:{CHAT}:words:words"));
    let chat = &mut update
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat;
    chat.id = CHAT;
    chat.kind = "supergroup".into();
    let effects = e.handle(&update, AT).await?;
    assert_private(&effects, CHAT);
    let panel = screen(&effects);
    assert!(
        !panel.body["text"]
            .as_str()
            .unwrap()
            .contains("回覆這則選單")
    );
    assert!(buttons(panel).iter().all(|b| b.get("url").is_none()));
    let session = settings::session(&e.db, &e.tenant, 2, AT).await?.unwrap();
    assert_eq!(session.chat, CHAT);
    assert_eq!(session.module, "words");
    // The fresh private prompt's message id is unknown, so it has no origin.
    assert!(session.origin.is_none());
    let reply = input("new\nwords");
    for kind in [
        "group reply to the old menu",
        "different actor",
        "edited private message",
    ] {
        let mut unrelated = reply.clone();
        let message = unrelated.message.as_mut().unwrap();
        match kind {
            "group reply to the old menu" => {
                message.chat.id = CHAT;
                message.chat.kind = "supergroup".into();
                message.reply_to_message = update
                    .callback_query
                    .as_ref()
                    .unwrap()
                    .message
                    .clone()
                    .map(Box::new);
            }
            "different actor" => {
                message.chat.id = 7;
                message.from.as_mut().unwrap().id = 7;
            }
            _ => unrelated.edited_message = unrelated.message.take(),
        }
        e.handle(&unrelated, AT).await?;
        let saved: Value = e.db.settings(&e.scope(CHAT), "words").await?;
        assert!(saved.is_null(), "{kind}");
        assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    }
    let effects = e.handle(&reply, AT).await?;
    let panel = screen(&effects);
    assert_eq!(panel.method, "sendMessage");
    assert_eq!(panel.body["chat_id"], 2);
    let saved: Value = e.db.settings(&e.scope(CHAT), "words").await?;
    assert_eq!(saved["words"], json!(["new", "words"]));
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    Ok(())
}
#[tokio::test]
async fn menu_presets_and_deep_links_cannot_bypass_scope_or_changed_authority() -> Result<()> {
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([CHAT], [2])?;
    for data in [
        "ginfo:-9999",
        "bindui:-9999",
        "scancel:-9999:spam",
        "p:-9999:spam:mute_seconds:300",
    ] {
        api.calls.lock().unwrap().clear();
        assert!(e.handle(&callback(data), AT).await.is_err());
        assert!(api.calls.lock().unwrap().is_empty());
    }
    assert!(
        e.handle(&input("/start edit_-9999_words_words"), AT)
            .await
            .is_err()
    );
    e.handle(&callback(&format!("f:{CHAT}:spam:mute_seconds")), AT)
        .await?;
    *api.member.lock().unwrap() = Some(json!({"status":"left"}));
    // Gone from the group without a member update: the preview may show, but
    // the live check refuses the change (someone listed operates only while
    // in the group, 1.1), the real page comes back with the reason, nothing
    // is stored.
    let effects = e
        .handle(&callback(&format!("p:{CHAT}:spam:mute_seconds:300")), AT)
        .await?;
    assert!(
        effects
            .iter()
            .any(|x| x.body["_after_send"]["hint"] == true)
    );
    assert!(effects.iter().any(|x| x.body.get("reply_markup").is_some()));
    let saved: Value = e.db.settings(&e.scope(CHAT), "spam").await?;
    assert!(saved.is_null());
    Ok(())
}

#[tokio::test]
async fn managed_access_allows_new_administrators_to_bind_multiple_groups_without_replacing_settings()
-> Result<()> {
    const SECOND: i64 = -1002;
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([CHAT], [2])?;
    let first_words = json!({"words":["first group only"],"enabled":false});
    e.db.put_settings(&e.scope(CHAT), "words", &first_words)
        .await?;
    let bind_command = |chat: i64, actor: i64, id: i64| {
        let mut update = input("/bind");
        update.update_id = id;
        let message = update.message.as_mut().unwrap();
        message.chat.id = chat;
        message.chat.kind = "supergroup".into();
        message.message_id = id;
        message.from.as_mut().unwrap().id = actor;
        update
    };

    api.requests.lock().unwrap().clear();
    assert!(
        e.handle(&bind_command(SECOND, 3, 100), AT)
            .await?
            .is_empty()
    );
    assert!(api.requests.lock().unwrap().is_empty());

    // A new administrator and group do not need an admission-list entry;
    // the bot's owner lists them on its 授權名單.
    e.access = Access::managed();
    gouer::bot::operators::add(&e.db, &e.tenant, 3, 1, AT).await?;
    for (id, chat) in [(101, SECOND), (102, CHAT), (103, SECOND)] {
        let effects = e.handle(&bind_command(chat, 3, id), AT).await?;
        assert_eq!(screen(&effects).body["chat_id"], 3);
        assert_eq!(screen(&effects).body["_on_reject"]["body"]["chat_id"], chat);
        assert!(
            screen(&effects).body["text"]
                .as_str()
                .unwrap()
                .contains("已啟用")
        );
        let notice = effects
            .iter()
            .find(|x| x.body["chat_id"] == chat)
            .expect("group notice");
        assert!(notice.body.get("reply_markup").is_none());
        assert!(notice.body["text"].as_str().unwrap().contains("已綁定"));
        assert!(notice.body["text"].as_str().unwrap().contains("私訊"));
    }
    let bindings: Vec<(i64, i64)> = sqlx::query_as(
        &e.db
            .sql("SELECT chat_id,owner_id FROM chats WHERE tenant=? AND active=1 ORDER BY chat_id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(bindings, vec![(SECOND, 2), (CHAT, 2)]);
    assert_eq!(
        e.db.settings::<Value>(&e.scope(CHAT), "words").await?,
        first_words
    );
    assert!(
        e.db.settings::<Value>(&e.scope(SECOND), "words")
            .await?
            .is_null()
    );

    e.handle(&callback(&format!("s:{SECOND}:spam:penalty:mute")), AT)
        .await?;
    let second_spam: Value = e.db.settings(&e.scope(SECOND), "spam").await?;
    assert_eq!(second_spam["penalty"], "mute");
    assert!(
        e.db.settings::<Value>(&e.scope(CHAT), "spam")
            .await?
            .is_null()
    );
    let list = e.handle(&callback("groups:0"), AT).await?;
    for chat in [CHAT, SECOND] {
        assert!(
            buttons(screen(&list))
                .iter()
                .any(|button| { button["callback_data"] == format!("manage:{chat}") })
        );
        let panel = e.handle(&callback(&format!("manage:{chat}")), AT).await?;
        assert_in_place(&panel, 2);
        // The panel is that group's: its entries carry the chat id.
        assert!(
            screen(&panel).body["reply_markup"]
                .to_string()
                .contains(&format!("m:{chat}:welcome"))
        );
    }

    let mut other_private = callback_in("groups:0", 3, "private");
    other_private.callback_query.as_mut().unwrap().from.id = 3;
    let other_list = e.handle(&other_private, AT).await?;
    assert_in_place(&other_list, 3);
    // Their groups, 我的標籤, the add-to-group link, and 首頁.
    assert_eq!(buttons(screen(&other_list)).len(), 5);
    assert!(buttons(screen(&other_list)).iter().any(|b| {
        b["url"]
            .as_str()
            .is_some_and(|u| u.contains("startgroup=true"))
    }));

    // Gone from the groups: someone listed operates only while in them.
    *api.member.lock().unwrap() = Some(json!({"status":"left"}));
    for chat in [CHAT, SECOND] {
        assert!(e.handle(&bind_command(chat, 2, 104), AT).await.is_err());
    }
    assert!(e.handle(&bind_command(-1003, 7, 105), AT).await.is_err());
    assert_eq!(
        e.db.settings::<Value>(&e.scope(CHAT), "words").await?,
        first_words
    );
    assert_eq!(
        e.db.settings::<Value>(&e.scope(SECOND), "spam").await?,
        second_spam
    );
    Ok(())
}
#[tokio::test]
async fn unchanged_menu_refresh_only_answers_the_callback_and_previews_stay_separate() -> Result<()>
{
    let (e, _) = setup().await?;
    let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
    let body = &screen(&effects).body;
    let mut refresh = callback(&format!("manage:{CHAT}"));
    let source = refresh
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap();
    source.text = Some(ui::plain_text(body));
    source
        .extra
        .insert("reply_markup".into(), body["reply_markup"].clone());
    // Unchanged menu: nothing to send (the acknowledgement goes out at pickup).
    let effects = e.handle(&refresh, AT).await?;
    assert!(effects.is_empty(), "{effects:?}");
    let preview = Effect::message(2, "A content preview");
    let effects = ui::present_callback(
        refresh.callback_query.as_ref().unwrap(),
        99,
        "test_bot",
        "zh-TW",
        vec![preview],
    );
    assert_eq!(effects[0].method, "sendMessage");
    Ok(())
}
#[tokio::test]
async fn channel_dashboard_omits_group_only_controls_and_information_has_real_counts() -> Result<()>
{
    let (e, api) = setup().await?;
    *api.kind.lock().unwrap() = Some("channel".into());
    let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
    let panel = screen(&effects);
    assert!(panel.body["text"].as_str().unwrap().contains("頻道管理"));
    for key in ["spam", "verification", "night", "points"] {
        assert!(
            !buttons(panel)
                .iter()
                .any(|b| b["callback_data"] == format!("m:{CHAT}:{key}"))
        );
    }
    let effects = e.handle(&callback(&format!("ginfo:{CHAT}")), AT).await?;
    let text = screen(&effects).body["text"].as_str().unwrap();
    assert!(text.contains("12"));
    assert!(text.contains("&lt;tag&gt;"));
    Ok(())
}

fn callback_in(data: &str, chat: i64, kind: &str) -> Update {
    let mut update = callback(data);
    let source = update
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap();
    source.chat.id = chat;
    source.chat.kind = kind.into();
    update
}
fn assert_in_place(effects: &[Effect], destination: i64) {
    let panel = screen(effects);
    assert_eq!(panel.method, "editMessageText", "{effects:?}");
    assert_eq!(panel.body["chat_id"], destination);
    assert_eq!(panel.body["message_id"], 11);
    // The menu itself (message 11) is edited in place, never resent or deleted;
    // the actor's typed input may be removed (single screen, D6).
    assert!(effects.iter().all(|e| e.method != "sendMessage"
        && !(e.method.starts_with("deleteMessage") && e.body["message_id"] == 11)));
    assert!(effects.iter().all(|e| e.body.get("_ui").is_none()));
}
/// A management menu triggered in `origin` lands in the actor's private chat (2):
/// in place when the click came from the private menu, as a fresh private message
/// with the group fallback attached when it came from a group. Nothing menu-like
/// goes to the group.
fn assert_private(effects: &[Effect], origin: i64) {
    if origin == 2 {
        return assert_in_place(effects, 2);
    }
    let panel = screen(effects);
    assert_eq!(panel.method, "sendMessage", "{effects:?}");
    assert_eq!(panel.body["chat_id"], 2);
    assert!(panel.body.get("message_id").is_none());
    assert_eq!(panel.body["_on_reject"]["body"]["chat_id"], origin);
    assert!(
        panel.body["_on_reject"]["body"]["reply_markup"]
            .to_string()
            .contains(&format!("start=manage_{origin}"))
    );
    assert!(effects.iter().all(|e| e.body["chat_id"] != origin));
    assert!(effects.iter().all(|e| e.method != "deleteMessage"));
    assert!(effects.iter().all(|e| e.body.get("_ui").is_none()));
    let answer = effects
        .iter()
        .find(|e| e.method == "answerCallbackQuery")
        .expect("callback acknowledged");
    assert!(answer.body["text"].as_str().is_some_and(|t| !t.is_empty()));
}
#[tokio::test]
async fn all_management_entries_open_in_the_private_chat_in_three_languages() -> Result<()> {
    let (e, api) = setup().await?;
    points_on(&e).await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        for (destination, kind) in [(2, "private"), (CHAT, "group"), (CHAT, "supergroup")] {
            for data in [
                format!("manage:{CHAT}"),
                format!("m:{CHAT}:spam"),
                format!("f:{CHAT}:spam:penalty"),
                format!("s:{CHAT}:spam:penalty:delete"),
                format!("f:{CHAT}:words:words"),
                format!("scancel:{CHAT}:words"),
                format!("m:{CHAT}:keywords"),
                format!("m:{CHAT}:lottery"),
                format!("m:{CHAT}:lottery:set"),
                format!("m:{CHAT}:more"),
                format!("m:{CHAT}:spam:pen"),
                format!("m:{CHAT}:spam:wl"),
                format!("m:{CHAT}:spam:more"),
                format!("m:{CHAT}:verification:more"),
                format!("m:{CHAT}:points:checkin"),
                format!("m:{CHAT}:night:time"),
                format!("f:{CHAT}:cleanup:whitelist:@spam/wl"),
                format!("members:{CHAT}:0"),
                format!("members:{CHAT}:1"),
                format!("member:{CHAT}:7"),
                format!("memberhistory:{CHAT}:0"),
                format!("pt:{CHAT}"),
                format!("ptselect:{CHAT}:0"),
                format!("ptuser:{CHAT}:7"),
                format!("pthistory:{CHAT}:0"),
                format!("ptself:{CHAT}"),
                format!("ptrank:{CHAT}"),
                format!("lib:kw:{CHAT}:0"),
                format!("lib:ann:{CHAT}:0"),
                format!("lib:lot:{CHAT}:0"),
                format!("rxlist:{CHAT}:0"),
                format!("ginfo:{CHAT}"),
                format!("perm:{CHAT}"),
                "languages".into(),
                "timezones".into(),
                "groups:0".into(),
                "home".into(),
                "lib:mat:2:0".into(),
            ] {
                let effects = e.handle(&callback_in(&data, destination, kind), AT).await?;
                if data.starts_with("s:") && destination == 2 {
                    // Shown in place before it is stored (D7): the handler sent
                    // the page itself and nothing else is left to deliver.
                    let page = page_after(&effects, &api);
                    assert_eq!(page.body["chat_id"], 2);
                    assert_eq!(page.body["message_id"], 11);
                    continue;
                }
                if data.starts_with("ptself:") || data.starts_with("ptrank:") {
                    // Member self-service stays where the button was pressed.
                    assert_in_place(&effects, destination);
                } else {
                    assert_private(&effects, destination);
                }
                if data != "home" {
                    follow_return_path(&e, effects, destination, kind, language).await?;
                }
            }
        }
    }
    // The private manage command opens management in that private chat too.
    let effects = e.handle(&input("/manage"), AT).await?;
    assert_eq!(screen(&effects).body["chat_id"], 2);
    Ok(())
}

// Follow the actual rendered return controls, not a fabricated home command.
async fn follow_return_path(
    e: &Engine,
    mut effects: Vec<Effect>,
    destination: i64,
    kind: &str,
    language: &str,
) -> Result<()> {
    // A rendered management menu lives in the private chat, so every further
    // click comes from that private message; a public self-service menu (member
    // points) stays in the group until a click leads into management or home.
    let mut destination = destination;
    let mut kind = kind;
    if screen(&effects).body["chat_id"] == 2 {
        (destination, kind) = (2, "private");
    }
    for _ in 0..6 {
        let data = buttons(screen(&effects))
            .into_iter()
            .find_map(|b| {
                let data = b["callback_data"].as_str()?;
                let label = b["text"].as_str()?;
                (data == "home"
                    || data.starts_with("scancel:")
                    || label.starts_with('«')
                    || label.contains("返回")
                    || label.contains("Back")
                    || label == "Group settings")
                    .then(|| data.to_owned())
            })
            .expect("every non-root menu needs a return control");
        let next = e.handle(&callback_in(&data, destination, kind), AT).await?;
        if screen(&next).body["chat_id"] == 2 {
            assert_private(&next, destination);
            (destination, kind) = (2, "private");
        } else {
            assert_in_place(&next, destination);
        }
        if data == "home" {
            // The start screen greets and names the bot (reference layout, A8).
            let _ = language;
            assert!(
                screen(&next).body["text"]
                    .as_str()
                    .unwrap()
                    .contains("@test_bot")
            );
            return Ok(());
        }
        effects = next;
    }
    anyhow::bail!("return controls did not reach the main menu")
}

#[tokio::test]
async fn every_setting_input_and_choice_can_cancel_back_without_saving() -> Result<()> {
    let (e, _) = setup().await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        for (destination, kind) in [(2, "private"), (CHAT, "supergroup")] {
            for module in settings::modules() {
                let before = settings::current(&e.db, &e.scope(CHAT), module.key).await?;
                for field in module.fields {
                    if matches!(field.input, settings::Input::Bool) {
                        continue;
                    }
                    let effects = e
                        .handle(
                            &callback_in(
                                &format!("f:{CHAT}:{}:{}", module.key, field.key),
                                destination,
                                kind,
                            ),
                            AT,
                        )
                        .await?;
                    follow_return_path(&e, effects, destination, kind, language).await?;
                    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
                    assert_eq!(
                        settings::current(&e.db, &e.scope(CHAT), module.key).await?,
                        before
                    );
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn command_results_and_member_point_queries_have_working_return_controls() -> Result<()> {
    let (e, _) = setup().await?;
    points_on(&e).await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        for (destination, kind) in [(2, "private"), (CHAT, "supergroup")] {
            for command in ["/help", "/cancel", "/id", "/info"] {
                let mut update = input(command);
                let message = update.message.as_mut().unwrap();
                message.chat.id = destination;
                message.chat.kind = kind.into();
                let effects = e.handle(&update, AT).await?;
                if destination < 0 {
                    // Group command replies carry no menu buttons at all.
                    assert!(effects.iter().all(|x| x.body.get("reply_markup").is_none()));
                    assert!(effects.iter().all(|x| x.body["chat_id"] == destination));
                } else {
                    follow_return_path(&e, effects, destination, kind, language).await?;
                }
            }
        }
        e.db.set_preferences(&e.tenant, 7, language, "Asia/Taipei")
            .await?;
        for data in [format!("ptself:{CHAT}"), format!("ptrank:{CHAT}")] {
            let mut update = callback_in(&data, CHAT, "supergroup");
            update.callback_query.as_mut().unwrap().from.id = 7;
            let effects = e.handle(&update, AT).await?;
            assert!(
                buttons(screen(&effects))
                    .iter()
                    .any(|b| b["callback_data"] == "home")
            );
            assert!(
                !buttons(screen(&effects))
                    .iter()
                    .any(|b| b["callback_data"] == format!("pt:{CHAT}"))
            );
            // Home from a public group menu opens privately for that member.
            update.callback_query.as_mut().unwrap().data = "home".into();
            let home = e.handle(&update, AT).await?;
            assert_eq!(screen(&home).method, "sendMessage");
            assert_eq!(screen(&home).body["chat_id"], 7);
            update.callback_query.as_mut().unwrap().data = format!("manage:{CHAT}");
            assert!(e.handle(&update, AT).await.is_err());
        }
    }
    // Returning home also ends a pending input without changing its value.
    e.handle(&callback(&format!("f:{CHAT}:words:words")), AT)
        .await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    e.handle(&callback("home"), AT).await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn welcome_previews_keep_content_and_return_to_settings_privately() -> Result<()> {
    use gouer::content::message::{Content, Welcome};
    let (e, _) = setup().await?;
    for language in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        for media in [None, Some("photo"), Some("video"), Some("sticker")] {
            let welcome = Welcome {
                content: Content {
                    text: "Preview {USER}".into(),
                    media_kind: media.map(str::to_owned),
                    file_id: media.map(|_| "preview-file".into()),
                    buttons: vec![vec![
                        json!({"text":"Existing link","url":"https://example.org"}),
                    ]],
                    ..Default::default()
                },
                ..Default::default()
            };
            e.db.put_settings(&e.scope(CHAT), "welcome", &welcome)
                .await?;
            for (destination, kind) in [(2, "private"), (CHAT, "supergroup")] {
                let effects = e
                    .handle(
                        &callback_in(&format!("preview:{CHAT}:welcome"), destination, kind),
                        AT,
                    )
                    .await?;
                let preview = screen(&effects);
                assert_eq!(preview.body["chat_id"], 2);
                assert_eq!(buttons(preview)[0]["url"], "https://example.org");
                assert_eq!(
                    buttons(preview).last().unwrap()["callback_data"],
                    format!("m:{CHAT}:welcome")
                );
                if let Some(media) = media {
                    assert_eq!(preview.body[media], "preview-file");
                }
                // Media previews remain separate content. Their return opens a
                // text menu locally; text previews replace the clicked text.
                let mut update = callback_in(&format!("m:{CHAT}:welcome"), destination, kind);
                if media.is_some() {
                    update
                        .callback_query
                        .as_mut()
                        .unwrap()
                        .message
                        .as_mut()
                        .unwrap()
                        .text = None;
                }
                let returned = e.handle(&update, AT).await?;
                assert_eq!(screen(&returned).body["chat_id"], 2);
                assert_eq!(
                    screen(&returned).method,
                    if media.is_some() || destination != 2 {
                        "sendMessage"
                    } else {
                        "editMessageText"
                    }
                );
                follow_return_path(&e, returned, destination, kind, language).await?;
                let saved: Welcome = e.db.settings(&e.scope(CHAT), "welcome").await?;
                assert_eq!(
                    serde_json::to_value(saved)?,
                    serde_json::to_value(&welcome)?
                );
            }
        }
    }
    Ok(())
}
#[tokio::test]
async fn group_navigation_delivers_private_menus_and_nothing_to_the_group() -> Result<()> {
    // Advance beyond enqueue timestamps while keeping callback permits valid.
    let at = chrono::Utc::now().timestamp() + 60;
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([CHAT], [2])?;
    for (index, data) in [
        format!("manage:{CHAT}"),
        format!("m:{CHAT}:spam"),
        format!("manage:{CHAT}"),
    ]
    .iter()
    .enumerate()
    {
        let mut update = callback_in(data, CHAT, "supergroup");
        update.update_id = index as i64 + 100;
        update.callback_query.as_mut().unwrap().id = format!("click-{index}");
        e.db.receive(&e.tenant, &update).await?;
        e.process(&update, at).await?;
        e.process(&update, at).await?;
        for _ in 0..20 {
            let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
                break;
            };
            execute_job_at(&e, &job, at).await?;
        }
    }
    let requests = api.requests.lock().unwrap();
    let sends: Vec<_> = requests
        .iter()
        .filter(|(method, _)| method == "sendMessage")
        .collect();
    assert_eq!(sends.len(), 3);
    let answers: Vec<_> = requests
        .iter()
        .filter(|(method, _)| method == "answerCallbackQuery")
        .collect();
    assert_eq!(answers.len(), 3);
    assert!(
        answers
            .iter()
            .all(|(_, body)| body["text"].as_str().is_some())
    );
    for (_, body) in sends {
        assert_eq!(body["chat_id"], 2);
        assert!(body.get("message_id").is_none());
        assert!(body["reply_markup"]["inline_keyboard"].is_array());
        assert!(
            body.as_object()
                .unwrap()
                .keys()
                .all(|k| !k.starts_with('_'))
        );
    }
    // Permission lookups may read the group; nothing is written there.
    assert!(requests.iter().all(|(method, body)| {
        !matches!(method.as_str(), "editMessageText" | "deleteMessage")
            && (method.starts_with("get") || body["chat_id"] != CHAT)
    }));
    Ok(())
}
#[tokio::test]
async fn editor_input_and_cancel_from_a_group_continue_in_the_private_menu() -> Result<()> {
    let (e, _) = setup().await?;
    let effects = e
        .handle(
            &callback_in(&format!("new:kw:{CHAT}"), CHAT, "supergroup"),
            AT,
        )
        .await?;
    assert_private(&effects, CHAT);
    // 新增 adds a row to the list and keeps the list (10-04, as a scheduled
    // post's does); the new reply's page opens from its row.
    let open = buttons(screen(&effects))
        .into_iter()
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|v| v.ends_with(":0:view"))
        })
        .unwrap()
        .to_owned();
    // The menu now lives in the private chat; further clicks come from there.
    let effects = e.handle(&callback_in(&open, 2, "private"), AT).await?;
    assert_in_place(&effects, 2);
    let field = buttons(screen(&effects))
        .into_iter()
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|v| v.ends_with(":title"))
        })
        .unwrap()
        .to_owned();
    let update = callback_in(&field, 2, "private");
    let effects = e.handle(&update, AT).await?;
    assert_in_place(&effects, 2);
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    let cancel = buttons(screen(&effects))[0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let effects = e.handle(&callback_in(&cancel, 2, "private"), AT).await?;
    assert_in_place(&effects, 2);
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    e.handle(&update, AT).await?;
    let reply = input("Renamed draft");
    let effects = e.handle(&reply, AT).await?;
    assert_in_place(&effects, 2);
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("Renamed draft")
    );
    Ok(())
}
#[test]
fn presentation_preserves_content_and_never_edits_a_foreign_or_media_message() {
    for (chat, kind) in [(2, "private"), (CHAT, "supergroup")] {
        let update = callback_in("home", chat, kind);
        let cb = update.callback_query.as_ref().unwrap();
        let preview = Effect::message(chat, "content preview");
        let elsewhere = ui::menu(-9999, "Another destination", vec![]);
        let menu = ui::menu(2, "New menu", vec![vec![ui::button("Return", "home")]]);
        let effects = ui::present_callback(
            cb,
            99,
            "test_bot",
            "zh-TW",
            vec![preview.clone(), elsewhere, menu.clone()],
        );
        assert_eq!(effects[0], preview);
        // Every management menu goes to the clicker's private chat, whatever the
        // producer wrote; only the last one replaces the private source message.
        assert_eq!(effects[1].method, "sendMessage");
        assert_eq!(effects[1].body["chat_id"], 2);
        assert_eq!(effects[2].body["chat_id"], 2);
        if chat == 2 {
            assert_eq!(effects[2].method, "editMessageText");
            assert!(effects[2].body.get("_on_reject").is_none());
        } else {
            assert_eq!(effects[2].method, "sendMessage");
            assert_eq!(effects[2].body["_on_reject"]["body"]["chat_id"], chat);
        }
        for invalid in [
            "foreign sender",
            "human sender",
            "missing sender",
            "media",
            "inaccessible",
        ] {
            let mut cb = cb.clone();
            let source = cb.message.as_mut().unwrap();
            match invalid {
                "foreign sender" => source.from.as_mut().unwrap().id = 100,
                "human sender" => source.from.as_mut().unwrap().is_bot = false,
                "missing sender" => source.from = None,
                "media" => source.text = None,
                _ => source.message_id = 0,
            }
            let effects = ui::present_callback(&cb, 99, "test_bot", "zh-TW", vec![menu.clone()]);
            assert_eq!(effects[0].method, "sendMessage", "{invalid}");
            assert!(effects[0].body.get("message_id").is_none());
        }
    }
}

#[tokio::test]
async fn invalid_private_input_gets_one_hint_and_preserves_the_pending_prompt() -> Result<()> {
    let (e, api) = setup().await?;
    let prompt = callback_in(&format!("f:{CHAT}:spam:mute_seconds"), CHAT, "supergroup");
    e.handle(&prompt, AT).await?;
    // The prompt was sent privately, so the value is typed in the private chat.
    let reply = input("invalid number");
    e.db.receive(&e.tenant, &reply).await?;
    e.process(&reply, AT).await?;
    e.process(&reply, AT).await?;
    for _ in 0..10 {
        let Some(job) = e.db.claim_job(&e.tenant, AT).await? else {
            break;
        };
        execute_job_at(&e, &job, AT).await?;
    }
    {
        let calls = api.requests.lock().unwrap();
        let replies: Vec<_> = calls.iter().filter(|(m, _)| m == "sendMessage").collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["chat_id"], 2);
        assert!(replies[0].1["text"].as_str().unwrap().contains("整數"));
    }
    let settings: Value = e.db.settings(&e.scope(CHAT), "spam").await?;
    assert!(settings.is_null());
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn the_main_panel_gives_every_feature_a_premium_emoji_and_names_banned_words() -> Result<()> {
    // 09-29 (R23, R27, F369): seven entries had plain glyphs only; (R64) the
    // Simplified 违禁词 entry read 关键词, beside 关键词回复.
    let (e, _) = setup().await?;
    // Preferences attach to a saved user; the first click creates the row.
    e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
    for (language, words, keywords) in [
        ("zh-CN", "违禁词", "关键词回复"),
        ("zh-TW", "違禁詞", "關鍵詞回覆"),
        ("en", "Banned words", "Keyword replies"),
    ] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Shanghai")
            .await?;
        let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
        let panel = screen(&effects);
        let mut ids = std::collections::HashSet::new();
        for button in buttons(panel) {
            let data = button["callback_data"].as_str().unwrap();
            if data == "groups:0:back" {
                continue;
            }
            let id = button["icon_custom_emoji_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{data} has no premium emoji"));
            assert!(ids.insert(id.to_owned()), "{data} repeats {id}");
            if data == format!("m:{CHAT}:words") {
                assert_eq!(button["text"], words);
            }
            if data == format!("m:{CHAT}:keywords") {
                assert_eq!(button["text"], keywords);
            }
        }
        // The words page names itself the same way.
        let page = e.handle(&callback(&format!("m:{CHAT}:words")), AT).await?;
        assert!(
            screen(&page).body["text"].as_str().unwrap().contains(words),
            "{language}"
        );
    }
    // Unbound, the panel adds 绑定此群组; it too has an emoji of its own
    // (邀请链接 once shared bind's 🔗).
    sqlx::query(
        &e.db
            .sql("UPDATE chats SET active=0 WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .execute(&e.db.pool)
    .await?;
    let effects = e.handle(&callback(&format!("manage:{CHAT}")), AT).await?;
    let unbound = buttons(screen(&effects));
    assert!(
        unbound
            .iter()
            .any(|b| b["callback_data"] == format!("bindui:{CHAT}")),
        "no bind entry"
    );
    let mut ids = std::collections::HashSet::new();
    for button in unbound {
        if let Some(id) = button["icon_custom_emoji_id"].as_str() {
            assert!(ids.insert(id.to_owned()), "{button} repeats {id}");
        }
    }
    // Settings pages' action buttons carry premium emoji too: 违禁词's 新增
    // and 列表, where they had ⊕ and 📋.
    let page = e.handle(&callback(&format!("m:{CHAT}:words")), AT).await?;
    let actions: Vec<&Value> = buttons(screen(&page))
        .into_iter()
        .filter(|b| {
            [
                format!("f:{CHAT}:words:words_add"),
                format!("m:{CHAT}:words:list"),
            ]
            .contains(&b["callback_data"].as_str().unwrap_or_default().to_owned())
        })
        .collect();
    assert_eq!(actions.len(), 2);
    for action in actions {
        assert!(action["icon_custom_emoji_id"].is_string(), "{action}");
        assert!(!action["text"].as_str().unwrap().starts_with('⊕'));
    }
    Ok(())
}

#[tokio::test]
async fn statistics_commands_and_tags_pages_lead_with_their_premium_emoji() -> Result<()> {
    // 09-29 (R27): their titles were plain 📊, 📋 and 🏷.
    let (e, _) = setup().await?;
    for (data, key) in [
        (format!("st:{CHAT}"), "stats"),
        (format!("gc:{CHAT}"), "group_commands"),
        (format!("tag:{CHAT}"), "group_tags"),
    ] {
        let effects = e.handle(&callback(&data), AT).await?;
        let text = screen(&effects).body["text"].as_str().unwrap().to_owned();
        let id = gouer::bot::emoji::entry(key).unwrap().id.unwrap();
        assert!(
            text.starts_with(&format!("<tg-emoji emoji-id=\"{id}\">")),
            "{data}: {text}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_members_group_start_falls_back_to_the_start_screen_not_the_panel() -> Result<()> {
    // 09-29 (R21, R24): a member's /start in a group sent the start screen
    // privately, but the fallback link (for a member who never opened the
    // private chat) opened the management panel, which refuses members.
    let (e, _) = setup().await?;
    let start: Update =
        serde_json::from_value(json!({"update_id":3,"message":{"message_id":3,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"G"},"from":{"id":7,"first_name":"Member"},
        "text":"/start","entities":[{"type":"bot_command","offset":0,"length":6}]}}))?;
    let effects = e.handle(&start, AT).await?;
    let home = effects
        .iter()
        .find(|x| x.body["chat_id"] == 7)
        .expect("the start screen goes to the member privately");
    let fallback = &home.body["_on_reject"]["body"];
    assert_eq!(fallback["chat_id"], CHAT);
    let link = fallback["reply_markup"]["inline_keyboard"][0][0]["url"]
        .as_str()
        .unwrap();
    assert_eq!(link, "https://t.me/test_bot?start=home");
    assert!(!link.contains("manage_"));
    // The group hears that the start screen (not a management menu) went.
    let notice = effects
        .iter()
        .find(|x| x.body["chat_id"] == CHAT && x.method == "sendMessage")
        .unwrap();
    assert_eq!(notice.body["text"], ui::text("zh-TW", "home_sent"));
    // The link's /start home opens the start screen for the member.
    let opened: Update = serde_json::from_value(
        json!({"update_id":4,"message":{"message_id":4,"date":AT,
        "chat":{"id":7,"type":"private"},"from":{"id":7,"first_name":"Member"},"text":"/start home"}}),
    )?;
    let effects = e.handle(&opened, AT).await?;
    let screen = screen(&effects);
    assert_eq!(screen.body["chat_id"], 7);
    assert!(
        buttons(screen)
            .iter()
            .any(|b| b["callback_data"] == "groups:0"),
        "{screen:?}"
    );
    Ok(())
}
