//! Language and presentation (A6): Simplified-first menus, hidden Traditional,
//! and conversion of hard-coded Traditional messages (characters, and since
//! 09-29 OpenCC's Taiwan-to-mainland phrases).
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        lang,
    },
    content::group,
    db::Database,
    model::Update,
    moderation::rules::WarnSettings,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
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
                Some(2) | Some(99) => {
                    json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":body["user_id"]}})
                }
                Some(id) => json!({"status":"member","user":{"id":id}}),
                None => json!({"status":"member"}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"群"}),
            "sendMessage" => json!({"message_id":50,"date":AT}),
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
    e.db.put_settings(
        &e.scope(CHAT),
        "permission",
        &json!({"permissions":["all"],"revision":1}),
    )
    .await?;
    Ok((e, api))
}
fn private(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":2,"type":"private"},"from":{"id":2,"first_name":"A"},"text":text}})).unwrap()
}
fn callback(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":2,"first_name":"A"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":2,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn buttons(effects: &[gouer::model::Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| e.body["reply_markup"]["inline_keyboard"].as_array())
        .flatten()
        .filter_map(|r| r.as_array())
        .flatten()
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn language_menu_hides_traditional_but_the_command_still_reaches_it() -> Result<()> {
    let (e, _) = setup().await?;
    let effects = e.handle(&callback(1, "languages"), AT).await?;
    let data = buttons(&effects);
    assert!(data.contains(&"language:zh-CN".to_owned()));
    assert!(data.contains(&"language:en".to_owned()));
    assert!(!data.iter().any(|d| d == "language:zh-TW"));
    // Hidden path: /language zh-TW in private.
    let effects = e.handle(&private(2, "/language zh-TW"), AT).await?;
    assert_eq!(e.db.preferences(&e.tenant, 2).await?.0, "zh-TW");
    // The start screen greets in the chosen script (reference layout, A8).
    assert!(
        effects[0].body["text"]
            .as_str()
            .unwrap()
            .contains("管理頻道和群組")
    );
    e.handle(&private(3, "/language zh-CN"), AT).await?;
    assert_eq!(e.db.preferences(&e.tenant, 2).await?.0, "zh-CN");
    assert!(e.handle(&private(4, "/language xx"), AT).await.is_err());
    // Start screen (reference layout): channels | groups, quick publish | clone,
    // timezone | Languages.
    let home = e.handle(&callback(5, "home"), AT).await?;
    let rows = home[0].body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(rows[0][0]["callback_data"], "channels:0");
    assert_eq!(rows[0][1]["callback_data"], "groups:0");
    assert_eq!(rows[1][1]["callback_data"], "clone");
    assert_eq!(rows[2][0]["callback_data"], "timezones");
    assert_eq!(rows[2][1]["callback_data"], "languages");
    assert!(home[0].body["text"].as_str().unwrap().contains("@test_bot"));
    Ok(())
}

#[tokio::test]
async fn hard_coded_traditional_text_is_converted_for_simplified_readers() -> Result<()> {
    // 09-29: mainland words too (設定 is 设置, see
    // phrases_convert_taiwan_terms_before_characters).
    assert_eq!(
        lang::localize("zh-CN", "你不符合群主設定的機器人管理條件。"),
        "你不符合群主设置的机器人管理条件。"
    );
    assert_eq!(lang::localize("zh-TW", "設定"), "設定");
    assert_eq!(lang::localize("en", "設定"), "設定");
    // The full OpenCC table covers what the first 178-character one missed,
    // and member names inside mention links keep their own script.
    assert_eq!(lang::localize("zh-CN", "業務範圍"), "业务范围");
    assert_eq!(
        lang::localize(
            "zh-CN",
            "用戶 <a href=\"tg://user?id=7\">陳曉華</a> 已被警告 (1/3)，<a href=\"tg://user?id=8\">張偉</a> 未處理"
        ),
        "用户 <a href=\"tg://user?id=7\">陳曉華</a> 已被警告 (1/3)，<a href=\"tg://user?id=8\">張偉</a> 未处理"
    );
    let (e, _) = setup().await?;
    // Preferences attach to a saved user; the first message creates the row.
    e.handle(&private(5, "/start"), AT).await?;
    e.db.set_preferences(&e.tenant, 2, "zh-CN", "Asia/Shanghai")
        .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let reply: Update = serde_json::from_value(
        json!({"update_id":6,"message":{"message_id":6,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":2,"first_name":"A"},"text":"警告",
        "reply_to_message":{"message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":42,"first_name":"M"},"text":"hi"}}}),
    )?;
    // The warning is a notice to the group (09-29 R47): one format and one
    // language, the deployment's, whoever gave it (these tests run in the
    // built-in zh-TW), quoting the word it answers.
    let effects = e.handle(&reply, AT).await?;
    let text = effects[0].body["text"].as_str().unwrap();
    assert_eq!(lang::default_language(), "zh-TW");
    assert_eq!(
        text, "⚠️ 用戶 <a href=\"tg://user?id=42\">M</a> 已被警告 (1/3)。",
        "{text}"
    );
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 6);
    Ok(())
}

#[tokio::test]
async fn group_replies_follow_the_language_of_who_asked() -> Result<()> {
    // 09-27: check-in, balance and ranking replies were Traditional for
    // everyone; now each follows the asking member's language.
    let (e, _) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "points", &json!({"enabled":true}))
        .await?;
    let said = |id: i64, from: i64, text: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"M"},"text":text}}))
        .unwrap()
    };
    let reply = |effects: Vec<gouer::model::Effect>| -> String {
        effects
            .iter()
            .filter(|x| x.method == "sendMessage" && x.body["chat_id"] == CHAT)
            .filter_map(|x| x.body["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Two members: one reads Simplified, one English.
    for (id, member, language) in [(1, 41, "zh-CN"), (2, 42, "en")] {
        e.handle(&said(id, member, "hi"), AT).await?;
        e.db.set_preferences(&e.tenant, member, language, "Asia/Shanghai")
            .await?;
    }
    let text = reply(e.handle(&said(3, 41, "签到"), AT).await?);
    assert!(
        text.starts_with("签到成功") && text.contains("当前"),
        "{text}"
    );
    let text = reply(e.handle(&said(4, 41, "签到"), AT).await?);
    assert!(text.starts_with("今天已签到"), "{text}");
    let text = reply(e.handle(&said(5, 42, "jf"), AT).await?);
    assert!(text.starts_with("Points: "), "{text}");
    let text = reply(e.handle(&said(6, 42, "积分排名"), AT).await?);
    assert!(text.starts_with("Points ranking"), "{text}");
    Ok(())
}

/// The string literal starting at `s[0] == '"'`, unescaped; None if it is not one.
fn literal(s: &str) -> Option<String> {
    let mut chars = s.chars();
    if chars.next() != Some('"') {
        return None;
    }
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}
fn chinese(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}
/// Every message an error carries (bail!, anyhow!, .context, ensure!).
fn error_messages(source: &str) -> Vec<String> {
    let mut found = vec![];
    for marker in ["bail!(", "anyhow!(", ".context("] {
        for (at, _) in source.match_indices(marker) {
            let rest = source[at + marker.len()..].trim_start();
            if let Some(text) = literal(rest) {
                found.push(text);
            }
        }
    }
    // ensure!(condition, "message"): the last literal before the closing paren.
    for (at, _) in source.match_indices("ensure!(") {
        let body = &source[at + "ensure!(".len()..];
        let (mut depth, mut quoted, mut escaped, mut last) = (0i32, false, false, None);
        for (i, c) in body.char_indices() {
            if quoted {
                match (escaped, c) {
                    (true, _) => escaped = false,
                    (false, '\\') => escaped = true,
                    (false, '"') => quoted = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => {
                    quoted = true;
                    last = literal(&body[i..]);
                }
                '(' => depth += 1,
                ')' if depth == 0 => break,
                ')' => depth -= 1,
                _ => {}
            }
        }
        found.extend(last);
    }
    found
}

#[test]
fn every_chinese_error_message_has_simplified_and_english() {
    // 09-27: about two hundred messages had no translation and were never
    // shown; each now has its three-language entry, and a new one without it
    // fails here.
    let mut sources = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut files = vec![];
    while let Some(dir) = sources.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    let mut checked = std::collections::BTreeSet::new();
    let mut missing = vec![];
    for file in files {
        for text in error_messages(&std::fs::read_to_string(&file).unwrap()) {
            if !chinese(&text) || text.contains('{') || !checked.insert(text.clone()) {
                continue;
            }
            let error = anyhow::anyhow!(text.clone());
            let english = gouer::bot::editor::error_text(&error, "en").unwrap_or_default();
            let simplified = gouer::bot::editor::error_text(&error, "zh-CN").unwrap_or_default();
            if english.is_empty() || chinese(&english) || simplified.is_empty() {
                missing.push(format!("{}: {text}", file.display()));
            }
        }
    }
    assert!(checked.len() > 250, "only {} messages found", checked.len());
    assert!(
        missing.is_empty(),
        "no translation:\n{}",
        missing.join("\n")
    );
}

#[test]
fn phrases_convert_taiwan_terms_before_characters() {
    // 09-29 (R25, F290): OpenCC's tw2sp. Taiwan terms become mainland words
    // before the characters change, which character tables alone never did
    // (訊息 was 讯息, 軟體 软体, 使用者 使用者).
    for (taiwan, mainland) in [
        ("訊息", "消息"),
        ("軟體", "软件"),
        ("使用者設定", "用户设置"),
        ("影片連結", "视频链接"),
        ("請傳送檔案", "请发送文件"),
        ("伺服器位址", "服务器地址"),
    ] {
        assert_eq!(lang::localize("zh-CN", taiwan), mainland, "{taiwan}");
    }
    // Traditional phrases take the longest match before single characters:
    // 乾 alone is 干, but 乾坤 keeps it.
    assert_eq!(lang::localize("zh-CN", "乾淨"), "干净");
    assert_eq!(lang::localize("zh-CN", "乾坤"), "乾坤");
    assert_eq!(lang::localize("zh-CN", "頭髮"), "头发");
    // Words the mainland says as they are stay (KEEP): not 查找, 激活, 智能.
    assert_eq!(lang::localize("zh-CN", "查詢失敗"), "查询失败");
    assert_eq!(lang::localize("zh-CN", "啟用驗證"), "启用验证");
    assert_eq!(lang::localize("zh-CN", "智慧模式"), "智慧模式");
    // A longer term still converts although its start is kept (資料 stays,
    // 資料庫 is 数据库).
    assert_eq!(lang::localize("zh-CN", "資料庫的資料"), "数据库的资料");
    // Other readers and member names in mention links are untouched.
    assert_eq!(lang::localize("zh-TW", "訊息"), "訊息");
    assert_eq!(lang::localize("en", "訊息"), "訊息");
    assert_eq!(
        lang::localize(
            "zh-CN",
            "<a href=\"tg://user?id=7\">軟體訊息</a> 的訊息已刪除"
        ),
        "<a href=\"tg://user?id=7\">軟體訊息</a> 的消息已删除"
    );
    // Words typed in either script are compared character by character, so
    // a word matches whatever surrounds it: 設定 folds to 设定, not 设置.
    assert_eq!(lang::fold("設定"), "设定");
    assert_eq!(lang::fold("訊息"), "讯息");
    assert_eq!(lang::fold("撤銷警告"), lang::fold("撤销警告"));
}

#[test]
fn phrase_conversion_stays_quick_on_long_messages() {
    // Every group notice may pass through it: a 4,000-character message (a
    // Telegram message's size) converts a hundred times well within a
    // second even in a debug build.
    let text = "使用者的訊息包含軟體連結與影片，".repeat(250);
    lang::localize("zh-CN", "暖機");
    let started = std::time::Instant::now();
    for _ in 0..100 {
        assert!(lang::localize("zh-CN", &text).starts_with("用户的消息包含软件链接与视频"));
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn id_help_and_language_usage_read_in_the_readers_language() -> Result<()> {
    // 09-29 (R24, R25, R69): /id was Traditional for everyone, /help left out
    // the private commands and /id, and the /language usage offered zh-TW.
    let (e, _) = setup().await?;
    e.handle(&private(1, "/start"), AT).await?;
    let text_of = |effects: Vec<gouer::model::Effect>| -> String {
        effects
            .iter()
            .filter_map(|x| x.body["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Each language's own lines, so a /help or usage in the wrong language
    // fails here (the commands themselves read the same in all three).
    for (language, id, own, usage_opens) in [
        (
            "zh-CN",
            "用户编号：2\n聊天编号：2",
            ["【私聊】", "【群内】", "切换语言"],
            "用法：",
        ),
        (
            "zh-TW",
            "使用者編號：2\n聊天編號：2",
            ["【私聊】", "【群內】", "切換語言"],
            "用法：",
        ),
        (
            "en",
            "User ID: 2\nChat ID: 2",
            ["[Private chat]", "[In groups]", "switches the language"],
            "Usage:",
        ),
    ] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Shanghai")
            .await?;
        assert_eq!(text_of(e.handle(&private(2, "/id"), AT).await?), id);
        let help = text_of(e.handle(&private(3, "/help"), AT).await?);
        for line in own {
            assert!(help.contains(line), "{language} {line}: {help}");
        }
        for listed in [
            "/start",
            "/language",
            "/id",
            "/cancel",
            "/bind",
            "/mute",
            "/cq",
        ] {
            assert!(help.contains(listed), "{language} {listed}: {help}");
        }
        // Only the owners see /ads and /ai (none configured in this binary).
        assert!(!help.contains("/ads"), "{help}");
        assert!(!help.contains("zh-TW"), "{help}");
        let usage = e.handle(&private(4, "/language xx"), AT).await.unwrap_err();
        let shown = gouer::bot::editor::error_text(&usage, language).unwrap();
        assert!(shown.starts_with(usage_opens), "{language}: {shown}");
        assert!(shown.contains("/language zh-CN"), "{shown}");
        assert!(!shown.contains("zh-TW"), "{shown}");
    }
    // The hidden path still works.
    e.handle(&private(5, "/language zh-TW"), AT).await?;
    assert_eq!(e.db.preferences(&e.tenant, 2).await?.0, "zh-TW");
    // In a group /id names the group too.
    let group: Update =
        serde_json::from_value(json!({"update_id":6,"message":{"message_id":6,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":2,"first_name":"A"},"text":"/id"}}))?;
    let reply = text_of(e.handle(&group, AT).await?);
    assert!(reply.contains(&CHAT.to_string()), "{reply}");
    Ok(())
}

#[tokio::test]
async fn the_group_state_of_night_and_manual_close_reads_in_three_languages() -> Result<()> {
    // 09-29 (R26): the 「更多」 page of night mode and manual close, and the
    // permission re-check, were Traditional whatever the reader's language.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    assert_eq!(
        group::status(&e.db, &scope, "zh-CN").await?,
        "未套用全群发言限制。\n手动关群：关闭；夜间与手动限制都解除后才恢复发言。"
    );
    assert_eq!(
        group::status(&e.db, &scope, "zh-TW").await?,
        "未套用全群發言限制。\n手動關群：關閉；夜間與手動限制都解除後才恢復發言。"
    );
    let english = group::status(&e.db, &scope, "en").await?;
    assert!(
        english.starts_with("No group-wide restriction") && english.contains("Manual close: Off"),
        "{english}"
    );
    // The 「更多」 page itself, as a Simplified reader opens it.
    e.handle(&private(1, "/start"), AT).await?;
    e.db.set_preferences(&e.tenant, 2, "zh-CN", "Asia/Shanghai")
        .await?;
    let page = e
        .handle(&callback(2, &format!("m:{CHAT}:night:more")), AT)
        .await?;
    let shown = page
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(shown.contains("手动关群：关闭"), "{shown}");
    assert!(!shown.contains("手動關群"), "{shown}");
    Ok(())
}

#[tokio::test]
async fn payment_notices_read_in_the_buyers_language() -> Result<()> {
    // 09-29 review: the activation notice was Simplified for every buyer,
    // and a refused checkout spoke the deployment default, not the payer's.
    use gouer::payments::{self, Product, Provider, Receipt};
    let (e, _) = setup().await?;
    e.handle(&private(1, "/start"), AT).await?;
    let product = |id: &str, feature: &str| Product {
        id: id.into(),
        title: "Pro".into(),
        description: "test".into(),
        feature: feature.into(),
        provider: Provider::Stars,
        currency: "XTR".into(),
        amount_minor: 10,
        duration_seconds: 86400,
        digital_service: true,
    };
    payments::put_product(&e.db, &e.tenant, &product("group", "ai")).await?;
    payments::put_product(&e.db, &e.tenant, &product("clone", "clone")).await?;
    for (n, (language, chat, product_id, notice)) in [
        (
            "en",
            CHAT,
            "group",
            format!("Payment confirmed: Pro is now active for group {CHAT}."),
        ),
        (
            "zh-TW",
            CHAT,
            "group",
            format!("付款已確認，Pro已為群組 {CHAT} 開通。"),
        ),
        (
            "zh-CN",
            CHAT,
            "group",
            format!("付款已确认，Pro已为群组 {CHAT} 开通。"),
        ),
        (
            "en",
            2,
            "clone",
            "Payment confirmed: Pro is now active.".into(),
        ),
        ("zh-TW", 2, "clone", "付款已確認，Pro已開通。".into()),
    ]
    .into_iter()
    .enumerate()
    {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Shanghai")
            .await?;
        let order =
            payments::create(&e.db, &e.scope(chat), 2, product_id, &format!("r{n}"), AT).await?;
        let receipt = Receipt {
            provider: Provider::Stars,
            id: format!("receipt-{}-{n}", e.tenant),
            order_id: order.id.clone(),
            buyer: 2,
            currency: "XTR".into(),
            amount_minor: 10,
            paid_at: AT + 1,
            evidence: json!({}),
        };
        assert!(payments::apply_receipt(&e.db, &e.tenant, &receipt, AT + 1).await?);
        let body: String = sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE id=?"))
            .bind(format!("payment-confirmed:{}", order.id))
            .fetch_one(&e.db.pool)
            .await?;
        let body: Value = serde_json::from_str(&body)?;
        let text = body["body"]["text"].as_str().unwrap();
        assert!(text.starts_with(&notice), "{language}: {text}");
    }
    for (n, (language, refusal)) in [
        ("en", "The order expired"),
        ("zh-CN", "订单失效"),
        ("zh-TW", "訂單失效"),
    ]
    .into_iter()
    .enumerate()
    {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Shanghai")
            .await?;
        let checkout: Update = serde_json::from_value(json!({"update_id":20 + n,
            "pre_checkout_query":{"id":"checkout","from":{"id":2},"invoice_payload":"missing",
            "currency":"XTR","total_amount":10}}))?;
        let effects = e.handle(&checkout, AT).await?;
        assert_eq!(effects[0].body["ok"], false);
        let shown = effects[0].body["error_message"].as_str().unwrap();
        assert!(shown.starts_with(refusal), "{language}: {shown}");
    }
    Ok(())
}
