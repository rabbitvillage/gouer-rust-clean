//! 按鈕提示 (09-28): a private-menu click is acknowledged the moment it is
//! picked up, and a click can be answered only once, so a toast or alert its
//! handler adds later would never show. Such text heads the page the click
//! redraws, or comes as a hint when there is no page; errors come as hints;
//! clicks whose answer is the result itself, and every group click, keep
//! answering with the text. Each click is answered exactly once.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        ui,
    },
    db::{Database, now, now_millis},
    engagement::points,
    model::{Callback, Effect, Update},
    runtime::{self, execute_job_at},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const BOT: i64 = 99;
/// The private menu message the owner's clicks come from.
const MENU: i64 = 11;

/// OWNER is also the bot's owner (GOUER_OWNER_USERS) in this test binary, for
/// the /ai page.
fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) });
}

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    }
    /// Every answer given to this click.
    fn answers(&self, id: &str) -> Vec<Value> {
        self.calls("answerCallbackQuery")
            .into_iter()
            .filter(|b| b["callback_query_id"] == id)
            .collect()
    }
    /// What went to this chat by `method`.
    fn sent(&self, method: &str, chat: i64) -> Vec<Value> {
        self.calls(method)
            .into_iter()
            .filter(|b| b["chat_id"] == chat)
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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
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
            "sendMessage" | "sendDocument" => {
                json!({"message_id":900,"date":now(),"chat":{"id":body["chat_id"]}})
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
async fn setup() -> Result<(Engine, Arc<Api>)> {
    owners();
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
        // No ENCRYPTION_KEY: the /ai page refuses to take a key.
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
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
/// A click on the bot's menu in the clicker's private chat.
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":from,"first_name":"O"},"data":data,
        "message":{"message_id":MENU,"date":now(),"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
/// A click on the bot's message in the group.
fn group_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":from,"first_name":"M"},"data":data,
        "message":{"message_id":77,"date":now(),"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":BOT,"is_bot":true},"text":"notice"}}}))
    .unwrap()
}
fn callback(update: &Update) -> &Callback {
    update.callback_query.as_ref().unwrap()
}
/// Wait up to five seconds for `done`.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
/// Receive and run one update as the bot does: the runtime's pickup (with its
/// early acknowledgement, handling, error feedback and the private fast
/// path), then every job left, then the acknowledgement task. Returns the
/// click's id.
async fn run(e: &Engine, api: &Api, update: &Update) -> Result<String> {
    e.db.receive_at_ms(&e.tenant, update, now_millis()).await?;
    settle(e, api, update).await
}
/// `run` for an update already in the inbox.
async fn settle(e: &Engine, api: &Api, update: &Update) -> Result<String> {
    runtime::process_pending(e, &tokio::sync::Notify::new(), &CancellationToken::new()).await?;
    for _ in 0..50 {
        let Some(job) = e.db.claim_job(&e.tenant, now() + 1).await? else {
            break;
        };
        execute_job_at(e, &job, now() + 1).await?;
    }
    let Some(click) = &update.callback_query else {
        return Ok(String::new());
    };
    let id = click.id.clone();
    eventually("the click's answer", || !api.answers(&id).is_empty()).await;
    Ok(id)
}
/// Put an update in the inbox with its attempts used up, as if handling it
/// had taken the process down each time.
async fn exhausted(e: &Engine, update: &Update) -> Result<()> {
    e.db.receive_at_ms(&e.tenant, update, now_millis()).await?;
    sqlx::query(
        &e.db
            .sql("UPDATE inbox SET attempts=3 WHERE tenant=? AND update_id=?"),
    )
    .bind(&e.tenant)
    .bind(update.update_id)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}
/// The click's only answer (it must have exactly one).
fn only_answer(api: &Api, id: &str) -> Value {
    let answers = api.answers(id);
    assert_eq!(answers.len(), 1, "{answers:?}");
    answers[0].clone()
}
/// The owner's private menu as the click left it (edited in place).
fn menu_text(api: &Api) -> String {
    api.sent("editMessageText", OWNER)
        .iter()
        .rev()
        .find(|b| b["message_id"] == MENU)
        .and_then(|b| b["text"].as_str().map(str::to_owned))
        .expect("the menu edited in place")
}
/// The D6 hints sent to `chat`, newest last. The hint mark is dropped before
/// the platform call, so it is read from the queued jobs (updates here are
/// numbered below 10, so the job ids sort in order); each must also have
/// reached the platform.
async fn hints(e: &Engine, api: &Api, chat: i64) -> Result<Vec<String>> {
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND kind='telegram' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let sent = api.sent("sendMessage", chat);
    let mut hints = vec![];
    for body in bodies {
        let job: Effect = serde_json::from_str(&body)?;
        if job.method != "sendMessage"
            || job.body["chat_id"] != chat
            || job.body["_after_send"]["hint"] != true
        {
            continue;
        }
        let text = job.body["text"].as_str().unwrap_or_default().to_owned();
        assert!(
            sent.iter().any(|b| b["text"] == text.as_str()),
            "hint not sent: {text}"
        );
        hints.push(text);
    }
    Ok(hints)
}
fn answer(text: &str, alert: bool, id: &str) -> Effect {
    let mut body = json!({"callback_query_id":id,"text":text});
    if alert {
        body["show_alert"] = json!(true);
    }
    Effect::new("answerCallbackQuery", body)
}
fn page(chat: i64, text: &str) -> Effect {
    ui::menu(
        chat,
        text,
        vec![vec![ui::button("« 返回", format!("manage:{CHAT}"))]],
    )
}
fn present(update: &Update, effects: Vec<Effect>) -> Vec<Effect> {
    ui::present(callback(update), BOT, "test_bot", "zh-CN", effects)
}

#[test]
fn a_private_clicks_toast_heads_the_page_it_redraws() {
    let update = click(1, OWNER, &format!("gc:{CHAT}:u"));
    assert!(ui::early_ack(callback(&update)));
    // A toast: ✅ on top, escaped for the page's HTML, and the page is edited
    // in place; the answer was given at pickup, so none is left here.
    let out = present(
        &update,
        vec![
            answer("菜单已更新 <b>", false, "cb1"),
            page(OWNER, "<b>群组命令</b>"),
        ],
    );
    assert!(
        out.iter().all(|x| x.method != "answerCallbackQuery"),
        "{out:?}"
    );
    let edited = out
        .iter()
        .find(|x| x.method == "editMessageText")
        .expect("the page in place");
    assert_eq!(edited.body["message_id"], MENU);
    assert_eq!(
        edited.body["text"],
        "✅ 菜单已更新 &lt;b&gt;\n\n<b>群组命令</b>"
    );
    // An alert: ⚠️ on top. Text that brings its own symbol keeps it alone.
    for (text, alert, head) in [
        ("没有可导入的设置。", true, "⚠️ 没有可导入的设置。\n\n"),
        ("⚡ 已排入发送。", false, "⚡ 已排入发送。\n\n"),
        ("❌ 仅限群管操作！", true, "❌ 仅限群管操作！\n\n"),
    ] {
        let out = present(
            &update,
            vec![answer(text, alert, "cb1"), page(OWNER, "页面")],
        );
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].body["text"], format!("{head}页面"));
    }
    // A page identical to the menu clicked is skipped; with the toast on top
    // it is not.
    let same: Update = serde_json::from_value(json!({"update_id":9,"callback_query":{
        "id":"cb9","from":{"id":OWNER,"first_name":"O"},"data":format!("ptclear:{CHAT}:1"),
        "message":{"message_id":MENU,"date":1,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"页面",
        "reply_markup":page(OWNER, "页面").body["reply_markup"]}}}))
    .unwrap();
    let plain = Effect::new("answerCallbackQuery", json!({"callback_query_id":"cb9"}));
    assert!(present(&same, vec![plain, page(OWNER, "页面")]).is_empty());
    let out = present(
        &same,
        vec![answer("已清空。", false, "cb9"), page(OWNER, "页面")],
    );
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0].method, "editMessageText");
    assert_eq!(out[0].body["text"], "✅ 已清空。\n\n页面");
    // No text: only the acknowledgement goes, as before.
    let out = present(
        &update,
        vec![
            Effect::new("answerCallbackQuery", json!({"callback_query_id":"cb1"})),
            page(OWNER, "页面"),
        ],
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].body["text"], "页面");
}

#[test]
fn a_private_clicks_toast_without_a_page_comes_as_a_hint() {
    let update = click(2, OWNER, &format!("invexp:{CHAT}"));
    assert!(ui::early_ack(callback(&update)));
    let document = Effect::new(
        "sendDocument",
        json!({"chat_id":OWNER,"caption":"邀请统计"}),
    );
    let out = present(
        &update,
        vec![answer("已导出，请查看文件。", false, "cb2"), document],
    );
    assert!(
        out.iter().all(|x| x.method != "answerCallbackQuery"),
        "{out:?}"
    );
    assert!(out.iter().any(|x| x.method == "sendDocument"));
    let hint = out
        .iter()
        .find(|x| x.method == "sendMessage")
        .expect("a hint");
    assert_eq!(hint.body["chat_id"], OWNER);
    assert_eq!(hint.body["text"], "已导出，请查看文件。");
    assert_eq!(hint.body["_after_send"]["hint"], true);
    // A page whose formatting is entities cannot take a line on top: it stays
    // as it is and the text comes as a hint.
    let mut formatted = Effect::message(OWNER, "预览");
    formatted.body["_ui"] = json!(true);
    formatted.body["entities"] = json!([{"type":"bold","offset":0,"length":2}]);
    formatted.body["reply_markup"] = json!({"inline_keyboard":[]});
    let out = present(&update, vec![answer("不能这样。", true, "cb2"), formatted]);
    let texts: Vec<&str> = out.iter().filter_map(|x| x.body["text"].as_str()).collect();
    assert_eq!(texts, ["预览", "不能这样。"], "{out:?}");
}

#[test]
fn group_clicks_and_pop_up_results_keep_answering_with_their_text() {
    // A group click was not acknowledged at pickup: its toast stays.
    let update = group_click(3, MEMBER, &format!("gc:{CHAT}:u"));
    assert!(!ui::early_ack(callback(&update)));
    let out = present(&update, vec![answer("不能这样。", true, "cb3")]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].method, "answerCallbackQuery");
    assert_eq!(out[0].body["text"], "不能这样。");
    assert_eq!(out[0].body["show_alert"], true);
    // Private clicks whose answer is the result itself answer from their
    // handler (the table in ui::answers_with_text).
    for data in [
        format!("v:{CHAT}:{OWNER}:abcdef012345:3"),
        // 驗證碼 🔄 (09-28): whether a new picture came is the answer.
        format!("vr:{CHAT}:abcdef012345"),
        "lottery:abc".to_owned(),
        format!("cardp:{CHAT}:n"),
        format!("imp:{CHAT}:{OTHER}:yes"),
    ] {
        let update = click(4, OWNER, &data);
        assert!(!ui::early_ack(callback(&update)), "{data}");
        let out = present(&update, vec![answer("验证成功。", true, "cb4")]);
        assert_eq!(out.len(), 1, "{data}");
        assert_eq!(out[0].body["text"], "验证成功。", "{data}");
    }
    // Everything else in private is acknowledged at pickup.
    for data in [
        format!("gc:{CHAT}:u"),
        format!("ptclear:{CHAT}:1"),
        format!("invexp:{CHAT}"),
        "ais:1:on".to_owned(),
        // 群內廣告 (09-28) on /ads.
        format!("ads:1:gpick:0:{CHAT}"),
        "ads:1:gon:0".to_owned(),
        "ed:abc:1:send_now".to_owned(),
        format!("imp:{CHAT}:{OTHER}"),
        format!("cardn:{CHAT}:0"),
    ] {
        assert!(ui::early_ack(callback(&click(5, OWNER, &data))), "{data}");
    }
}

#[tokio::test]
async fn private_success_toasts_show_on_the_page_and_each_click_is_answered_once() -> Result<()> {
    let (e, api) = setup().await?;
    // 群組命令: publishing the menu.
    let id = run(&e, &api, &click(1, OWNER, &format!("gc:{CHAT}:u"))).await?;
    assert_eq!(api.calls("setMyCommands").len(), 1);
    let ack = only_answer(&api, &id);
    assert!(ack.get("text").is_none(), "{ack}");
    let text = menu_text(&api);
    assert!(
        text.starts_with("✅ 菜单已更新，约半分钟后生效。\n\n"),
        "{text}"
    );
    // 積分: clearing the points, confirmed.
    let scope = e.scope(CHAT);
    points::adjust(&e.db, &scope, MEMBER, 20, "admin:1", "admin").await?;
    let id = run(
        &e,
        &api,
        &click(2, OWNER, &format!("ptclear:{CHAT}:{}", now())),
    )
    .await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    let text = menu_text(&api);
    assert!(text.starts_with("✅ 已清空 1 位成员的积分。\n\n"), "{text}");
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 0);
    Ok(())
}

/// AI 助手 (09-28): clearing the group's conversations, or its sticker
/// library, says so on top of the page the click redraws.
#[tokio::test]
async fn the_assistants_clearing_clicks_head_the_page_they_redraw() -> Result<()> {
    let (e, api) = setup().await?;
    let id = run(&e, &api, &click(1, OWNER, &format!("aic:{CHAT}:forgetyes"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    let text = menu_text(&api);
    assert!(
        text.starts_with("✅ 已清空本群的 AI 对话记忆。\n\n"),
        "{text}"
    );
    let (_, revision): (Value, i64) = e.db.settings_snapshot(&e.scope(CHAT), "aichat").await?;
    let id = run(
        &e,
        &api,
        &click(2, OWNER, &format!("aic:{CHAT}:stkclryes:{revision}")),
    )
    .await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    let text = menu_text(&api);
    assert!(text.starts_with("✅ 贴纸库已清空。\n\n"), "{text}");
    Ok(())
}

#[tokio::test]
async fn a_private_toast_without_a_page_arrives_as_a_hint() -> Result<()> {
    let (e, api) = setup().await?;
    // 統計: the invite export is a file, with no page to head.
    let id = run(&e, &api, &click(1, OWNER, &format!("invexp:{CHAT}"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert_eq!(api.sent("sendDocument", OWNER).len(), 1);
    assert_eq!(hints(&e, &api, OWNER).await?, ["已导出，请查看文件。"]);
    // Kept in the chat's hint slot, so the next screen removes it (D6).
    let slot: i64 =
        sqlx::query_scalar(&e.db.sql(
            "SELECT message_id FROM message_slots WHERE tenant=? AND chat_id=? AND slot='hint'",
        ))
        .bind(&e.tenant)
        .bind(OWNER)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(slot, 900);
    Ok(())
}

#[tokio::test]
async fn the_owners_ai_page_says_why_a_click_did_nothing() -> Result<()> {
    let (e, api) = setup().await?;
    let (_, revision) = gouer::moderation::ai::service_config(&e.db, &e.tenant).await?;
    // Nothing filled in: the switch stays off, and the owner is told why.
    let id = run(&e, &api, &click(1, OWNER, &format!("ais:{revision}:on"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert_eq!(
        hints(&e, &api, OWNER).await?,
        ["请先填入服务地址与密钥，才能开启总开关。"]
    );
    assert!(
        !gouer::moderation::ai::service_config(&e.db, &e.tenant)
            .await?
            .0
            .enabled
    );
    // No ENCRYPTION_KEY on the host: no key is taken.
    let id = run(&e, &api, &click(2, OWNER, &format!("ais:{revision}:key"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    let said = hints(&e, &api, OWNER).await?;
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.last().is_some_and(|t| t.contains("ENCRYPTION_KEY")),
        "{said:?}"
    );
    Ok(())
}

/// 群內廣告 (09-28): switching the group ad on before it has a text says
/// why, as a hint; the click is answered once and nothing changes.
#[tokio::test]
async fn the_owners_group_ad_switch_says_why_it_stays_off() -> Result<()> {
    let (e, api) = setup().await?;
    let (_, revision) = gouer::bot::ads::snapshot(&e.db, &e.tenant).await?;
    let id = run(&e, &api, &click(1, OWNER, &format!("ads:{revision}:gon:0"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert_eq!(
        hints(&e, &api, OWNER).await?,
        ["请先设置群内广告的文字，才能开启。"]
    );
    assert!(
        !gouer::bot::ads::load(&e.db, &e.tenant)
            .await?
            .group_ad
            .enabled
    );
    Ok(())
}

#[tokio::test]
async fn a_private_error_arrives_as_a_hint_and_the_click_is_answered_once() -> Result<()> {
    let (e, api) = setup().await?;
    // A button that no longer fits (a command that does not exist).
    let id = run(&e, &api, &click(1, OWNER, &format!("gc:{CHAT}:t:nosuch"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert_eq!(
        hints(&e, &api, OWNER).await?,
        ["按钮已失效，请重新打开菜单。"]
    );
    // A member on a group's management menu.
    let id = run(&e, &api, &click(2, MEMBER, &format!("gc:{CHAT}"))).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert_eq!(api.sent("sendMessage", MEMBER).len(), 1);
    let said = hints(&e, &api, MEMBER).await?;
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(!said[0].is_empty() && !said[0].contains('…'), "{said:?}");
    Ok(())
}

#[tokio::test]
async fn a_confirmed_import_answers_once_with_its_count() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(OTHER),
        "spam",
        &json!({"enabled":true,"links":true}),
    )
    .await?;
    // Not acknowledged at pickup: the handler's answer is the only one.
    let id = run(
        &e,
        &api,
        &click(1, OWNER, &format!("imp:{CHAT}:{OTHER}:yes")),
    )
    .await?;
    let answer = only_answer(&api, &id);
    assert_eq!(answer["text"], "已导入 1 项设置。", "{answer}");
    assert!(!menu_text(&api).contains("已导入"));
    Ok(())
}

#[tokio::test]
async fn group_clicks_keep_their_alert() -> Result<()> {
    let (e, api) = setup().await?;
    // A member on the AI review notice's button.
    let id = run(
        &e,
        &api,
        &group_click(1, MEMBER, &format!("ai:ok:{MEMBER}")),
    )
    .await?;
    let answer = only_answer(&api, &id);
    assert_eq!(answer["show_alert"], true);
    // The notice's language is the bot's default.
    assert!(
        answer["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("❌ ") && t.contains("業主") && t.contains("操作")),
        "{answer}"
    );
    // An error on a group click is the click's alert, not a private hint.
    let id = run(
        &e,
        &api,
        &group_click(2, OWNER, &format!("gc:{CHAT}:t:nosuch")),
    )
    .await?;
    let answer = only_answer(&api, &id);
    assert_eq!(answer["show_alert"], true);
    assert_eq!(answer["text"], "按钮已失效，请重新打开菜单。");
    assert!(api.sent("sendMessage", OWNER).is_empty());
    Ok(())
}

#[tokio::test]
async fn an_update_out_of_attempts_says_so_in_the_readers_language() -> Result<()> {
    let (e, api) = setup().await?;
    let member: gouer::model::User =
        serde_json::from_value(json!({"id":MEMBER,"is_bot":false,"first_name":"M"}))?;
    e.db.save_user(&e.tenant, &member).await?;
    e.db.set_preferences(&e.tenant, MEMBER, "en", "Asia/Shanghai")
        .await?;
    // A private click whose attempts ran out: acknowledged at pickup, not
    // run again, and the owner is told in Simplified Chinese by a hint.
    let update = click(1, OWNER, &format!("gc:{CHAT}:u"));
    exhausted(&e, &update).await?;
    let id = settle(&e, &api, &update).await?;
    assert!(only_answer(&api, &id).get("text").is_none());
    assert!(api.calls("setMyCommands").is_empty());
    assert_eq!(
        hints(&e, &api, OWNER).await?,
        ["操作未完成。请确认权限与设置，并重新打开菜单。"]
    );
    let state: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT state FROM inbox WHERE tenant=? AND update_id=?"),
    )
    .bind(&e.tenant)
    .bind(update.update_id)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(state, "failed");
    // A group click was not acknowledged: its only answer is the alert, in
    // the clicker's language.
    let update = group_click(2, MEMBER, &format!("ai:ok:{MEMBER}"));
    exhausted(&e, &update).await?;
    let id = settle(&e, &api, &update).await?;
    let answer = only_answer(&api, &id);
    assert_eq!(answer["show_alert"], true);
    assert_eq!(
        answer["text"],
        "The action was not completed. Check permissions and settings, then reopen the menu."
    );
    // A private message: a hint about the input.
    let message: Update = serde_json::from_value(json!({"update_id":3,"message":{
        "message_id":5,"date":now(),"chat":{"id":OWNER,"type":"private"},
        "from":{"id":OWNER,"first_name":"O"},"text":"hello"}}))?;
    exhausted(&e, &message).await?;
    settle(&e, &api, &message).await?;
    assert_eq!(
        hints(&e, &api, OWNER).await?.last().map(String::as_str),
        Some("操作未完成。请检查输入，或使用 /cancel 取消后重试。")
    );
    Ok(())
}
