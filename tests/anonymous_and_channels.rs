//! 處置修正 (09-28), as the user settled it item by item that evening: a word
//! or a command aimed at a channel identity (a member posting as a channel,
//! or the linked channel's automatic forward) does nothing and says nothing:
//! no ban, no count, no whitelist entry, no audit. The group's anonymous
//! administrators and Telegram's shared accounts cannot be targeted or
//! whitelisted. An anonymous administrator's word that acts for someone is
//! not run: a short hint (deleted after 15 seconds, one per group in 15
//! seconds) says to turn anonymity off and send it again.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor,
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
    moderation::{
        rules::{CleanupSettings, LinkBlockSettings, WarnSettings},
        sender::{ANONYMOUS_ADMIN, CHANNEL_BOT, TELEGRAM},
        warnings,
    },
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1_001_000_000_001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
/// An administrator without the right to restrict members.
const WEAK: i64 = 3;
const MEMBER: i64 = 42;
const BOT: i64 = 99;
/// A member's channel identity and the group's linked channel.
const CHANNEL: i64 = -1_002_222_333_444;
const LINKED: i64 = -1_009_999_888_777;
const HINT: &str = "匿名身分無法使用這個口令，請關閉匿名後再發。";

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
            .map(|(_, body)| body.clone())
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
            "getChatMember" => match body["user_id"].as_i64().unwrap_or(0) {
                OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                user @ (ADMIN | BOT) => json!({"status":"administrator","user":{"id":user},
                    "can_restrict_members":true,"can_delete_messages":true}),
                WEAK => json!({"status":"administrator","user":{"id":WEAK},
                    "can_delete_messages":true}),
                user => json!({"status":"member","user":{"id":user}}),
            },
            // A channel's own @name; any other name is not a public chat.
            "getChat" if body["chat_id"] == "@OurNews" => {
                json!({"id":CHANNEL,"type":"channel","title":"Our News","username":"OurNews"})
            }
            "getChat" if body["chat_id"].is_string() => {
                return Err(ApiError::Rejected {
                    code: 400,
                    retry_after: None,
                });
            }
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"Group",
                "linked_chat_id":LINKED,"permissions":{"can_send_messages":true}}),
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
    let api = Arc::new(Api {
        calls: Mutex::default(),
    });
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
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            bite: true,
            ..Default::default()
        },
    )
    .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}

// ---- senders and messages ------------------------------------------------------

fn member(id: i64) -> Value {
    json!({"from":{"id":id,"is_bot":false,"first_name":"Mem"}})
}
fn channel(id: i64, title: &str) -> Value {
    json!({"from":{"id":CHANNEL_BOT,"is_bot":true,"first_name":"Channel","username":"Channel_Bot"},
        "sender_chat":{"id":id,"type":"channel","title":title}})
}
fn anonymous() -> Value {
    json!({"from":{"id":ANONYMOUS_ADMIN,"is_bot":true,"first_name":"Group","username":"GroupAnonymousBot"},
        "sender_chat":{"id":CHAT,"type":"supergroup","title":"Group"},"author_signature":"Boss"})
}
/// The linked channel's post, forwarded into the group by Telegram.
fn automatic_forward() -> Value {
    json!({"from":{"id":TELEGRAM,"is_bot":false,"first_name":"Telegram"},
        "sender_chat":{"id":LINKED,"type":"channel","title":"Our channel"},
        "is_automatic_forward":true})
}
fn service() -> Value {
    json!({"from":{"id":TELEGRAM,"is_bot":false,"first_name":"Telegram"}})
}
fn post(id: i64, sender: Value, text: &str) -> Value {
    let mut message = json!({"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"Group"},"text":text});
    for (key, value) in sender.as_object().unwrap() {
        message[key] = value.clone();
    }
    message
}
fn update(message: Value) -> Update {
    serde_json::from_value(json!({"update_id":message["message_id"],"message":message})).unwrap()
}
fn said(id: i64, sender: Value, text: &str) -> Update {
    update(post(id, sender, text))
}
fn reply(id: i64, sender: Value, text: &str, to: Value) -> Update {
    let mut message = post(id, sender, text);
    message["reply_to_message"] = to;
    update(message)
}
/// `text` with its one `@name` marked as a mention, as Telegram sends it.
fn mentioning(id: i64, sender: Value, text: &str) -> Update {
    let mut message = post(id, sender, text);
    let at = text.find('@').expect("a mention");
    let offset = text[..at].encode_utf16().count();
    let length = text[at..]
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .encode_utf16()
        .count();
    message["entities"] = json!([{"type":"mention","offset":offset,"length":length}]);
    update(message)
}
fn private_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),
        "from":{"id":from,"first_name":"Owner"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}),
    )
    .unwrap()
}
fn private_said(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"Owner"},"text":text}}))
    .unwrap()
}

// ---- reading the results -------------------------------------------------------

fn texts(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("|")
}
fn punished(effects: &[Effect]) -> bool {
    effects.iter().any(|x| {
        matches!(
            x.method.as_str(),
            "banChatMember" | "banChatSenderChat" | "unbanChatSenderChat" | "restrictChatMember"
        )
    })
}
async fn count(e: &Engine, user: i64) -> Result<i64> {
    warnings::count(e, &e.scope(CHAT), user).await
}
async fn whitelist(e: &Engine) -> Result<Vec<i64>> {
    let cleanup: CleanupSettings = e.db.settings(&e.scope(CHAT), "cleanup").await?;
    Ok(cleanup.whitelist)
}
/// Every job of this bot: (id, due time, body).
async fn jobs(e: &Engine) -> Result<Vec<(String, i64, Value)>> {
    let rows: Vec<(String, i64, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT id,due_at,body FROM jobs WHERE tenant=? ORDER BY due_at,id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, due, body)| (id, due, serde_json::from_str(&body).unwrap()))
        .collect())
}
/// The anonymous hints queued so far.
async fn hints(e: &Engine) -> Result<Vec<Value>> {
    Ok(jobs(e)
        .await?
        .into_iter()
        .filter(|(id, ..)| id.contains(":anonhint:"))
        .map(|(_, _, body)| body)
        .collect())
}
/// Messages with a pending deletion.
async fn deletions(e: &Engine) -> Result<Vec<i64>> {
    let mut found: Vec<i64> = jobs(e)
        .await?
        .iter()
        .filter(|(_, _, body)| body["method"] == "deleteMessages")
        .filter_map(|(_, _, body)| body["body"]["message_ids"][0].as_i64())
        .collect();
    found.sort_unstable();
    Ok(found)
}
async fn audits(e: &Engine, action: &str) -> Result<Vec<(i64, Value)>> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as(&e.db.sql(
            "SELECT user_id,body FROM audit_log WHERE tenant=? AND action=? ORDER BY created_at",
        ))
        .bind(&e.tenant)
        .bind(action)
        .fetch_all(&e.db.pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(user, body)| (user, serde_json::from_str(&body).unwrap()))
        .collect())
}
/// Nothing was done to anyone: no moderation, warning, bite or whitelist
/// record, no count for any channel or shared account, no bitten member.
async fn nothing_recorded(e: &Engine) -> Result<()> {
    for action in [
        "moderation_command",
        "warning",
        "bite",
        "cleanup_whitelist",
        "link_door",
    ] {
        assert!(audits(e, action).await?.is_empty(), "{action}");
    }
    for user in [MEMBER, CHANNEL_BOT, TELEGRAM, ANONYMOUS_ADMIN] {
        assert_eq!(count(e, user).await?, 0, "{user}");
    }
    let bitten: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM bitten_members WHERE tenant=?"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(bitten, 0);
    assert!(whitelist(e).await?.is_empty());
    Ok(())
}
async fn drain(e: &Engine) -> Result<()> {
    for _ in 0..30 {
        let Some(job) = e.db.claim_job(&e.tenant, AT).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, AT).await?;
    }
    anyhow::bail!("job queue did not drain")
}

// ---- channel identities --------------------------------------------------------

#[tokio::test]
async fn reply_words_on_a_channel_identity_do_nothing_and_say_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let mut id = 100;
    // The default words, then a group's own.
    for (warn, cleanup) in [
        (
            WarnSettings {
                enabled: true,
                bite: true,
                ..Default::default()
            },
            CleanupSettings::default(),
        ),
        (
            WarnSettings {
                enabled: true,
                bite: true,
                warn_word: "警".into(),
                ban_word: "滚".into(),
                unmute_word: "放".into(),
                bite_word: "咬".into(),
                ..Default::default()
            },
            CleanupSettings {
                whitelist_word: "白".into(),
                unwhitelist_word: "黑".into(),
                ..Default::default()
            },
        ),
    ] {
        e.db.put_settings(&scope, "warn", &warn).await?;
        e.db.put_settings(&scope, "cleanup", &cleanup).await?;
        let words = [
            warn.warn_word.clone(),
            warn.ban_word.clone(),
            warn.unmute_word.clone(),
            warn.bite_word.clone(),
            cleanup.whitelist_word.clone(),
            cleanup.unwhitelist_word.clone(),
        ];
        // A member's channel identity and the linked channel's forward; the
        // owner, an administrator, and one without the right to restrict (no
        // "you lack the right" either: the target is looked at first).
        for target in [channel(CHANNEL, "Spam News"), automatic_forward()] {
            for actor in [OWNER, ADMIN, WEAK] {
                for word in &words {
                    id += 1;
                    let effects = e
                        .handle(
                            &reply(id, member(actor), word, post(7, target.clone(), "ad")),
                            AT,
                        )
                        .await?;
                    assert!(effects.is_empty(), "{actor} {word}: {effects:?}");
                }
            }
        }
    }
    nothing_recorded(&e).await?;
    assert!(jobs(&e).await?.is_empty());
    // Control: the same administrator, whom the owner did not authorize
    // (1.1), replying to a member is told why.
    let effects = e
        .handle(
            &reply(1, member(WEAK), "警", post(7, member(MEMBER), "hi")),
            AT,
        )
        .await?;
    assert!(texts(&effects).contains("你沒有業主的授權"), "{effects:?}");
    Ok(())
}

#[tokio::test]
async fn mentions_and_commands_aimed_at_channels_do_nothing_and_say_nothing() -> Result<()> {
    let (e, api) = setup().await?;
    // A channel identity posted: its shared account is now a known user.
    e.handle(&said(1, channel(CHANNEL, "News"), "hello"), AT)
        .await?;
    for (id, text) in [(2, "警告 @Channel_Bot"), (3, "封 @Channel_Bot 广告")] {
        let effects = e.handle(&mentioning(id, member(ADMIN), text), AT).await?;
        assert!(effects.is_empty(), "{text}: {effects:?}");
    }
    // The usual way: the channel's own @name, which no member has; asked
    // once, live, by that name.
    for (id, text) in [(4, "警告 @OurNews"), (5, "封 @OurNews 广告")] {
        let effects = e.handle(&mentioning(id, member(ADMIN), text), AT).await?;
        assert!(effects.is_empty(), "{text}: {effects:?}");
    }
    assert_eq!(
        api.calls("getChat")
            .iter()
            .filter(|body| body["chat_id"] == "@OurNews")
            .count(),
        2
    );
    // Shared accounts by number: Channel_Bot is every channel identity.
    let mut id = 6;
    for command in ["/ban", "/unban", "/mute", "/unmute", "/kick"] {
        id += 1;
        let text = format!("{command} {CHANNEL_BOT}");
        let effects = e.handle(&said(id, member(ADMIN), &text), AT).await?;
        assert!(effects.is_empty(), "{text}: {effects:?}");
    }
    // By a channel's id, with or without more, whoever sends it.
    id = 20;
    for actor in [ADMIN, WEAK, MEMBER] {
        for command in [
            format!("/ban {CHANNEL}"),
            format!("/ban {CHANNEL} 1h"),
            format!("/unban {CHANNEL}"),
            format!("/mute {CHANNEL} 10m"),
            format!("/unmute {CHANNEL}"),
            format!("/kick {CHANNEL}"),
            format!("/ban@test_bot {LINKED}"),
        ] {
            id += 1;
            let effects = e.handle(&said(id, member(actor), &command), AT).await?;
            assert!(effects.is_empty(), "{actor} {command}: {effects:?}");
        }
    }
    // By a reply to a channel identity or to the linked channel's forward.
    for target in [channel(CHANNEL, "News"), automatic_forward()] {
        for command in ["/ban", "/ban 1d", "/unban", "/mute", "/unmute", "/kick"] {
            id += 1;
            let effects = e
                .handle(
                    &reply(id, member(ADMIN), command, post(7, target.clone(), "ad")),
                    AT,
                )
                .await?;
            assert!(effects.is_empty(), "{command}: {effects:?}");
        }
    }
    nothing_recorded(&e).await?;
    // Through the whole pipeline: nothing is sent at all.
    let piped = said(90, member(ADMIN), &format!("/ban {CHANNEL}"));
    e.db.receive(&e.tenant, &piped).await?;
    e.process(&piped, AT).await?;
    drain(&e).await?;
    for method in [
        "sendMessage",
        "deleteMessage",
        "deleteMessages",
        "banChatMember",
        "banChatSenderChat",
        "unbanChatSenderChat",
    ] {
        assert!(api.calls(method).is_empty(), "{method}");
    }
    // Other targets are handled as before: a member is banned, a number that
    // is neither a member nor a channel is an invalid target.
    let effects = e
        .handle(&said(91, member(ADMIN), &format!("/ban {MEMBER}")), AT)
        .await?;
    assert!(punished(&effects));
    let error = e
        .handle(&said(92, member(ADMIN), "/ban -5"), AT)
        .await
        .expect_err("invalid target");
    assert_eq!(error.to_string(), "invalid moderation target");
    // A name that is no channel, and no member either, is still explained.
    let effects = e
        .handle(&mentioning(93, member(ADMIN), "警告 @nobody_here"), AT)
        .await?;
    assert!(
        texts(&effects).contains("找不到 @nobody_here"),
        "{effects:?}"
    );
    let recorded = audits(&e, "moderation_command").await?;
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].1["target"], MEMBER);
    Ok(())
}

#[tokio::test]
async fn anonymous_admins_and_service_accounts_are_refused_as_targets() -> Result<()> {
    let (e, _) = setup().await?;
    for (target, refusal) in [
        (anonymous(), "不能對匿名管理員執行此操作"),
        (service(), "不能對 Telegram 系統帳號執行此操作"),
    ] {
        for (id, word) in [(1, "封"), (2, "警告")] {
            let effects = e
                .handle(
                    &reply(id, member(ADMIN), word, post(7, target.clone(), "hi")),
                    AT,
                )
                .await?;
            assert!(texts(&effects).contains(refusal), "{word}: {effects:?}");
            assert!(!punished(&effects), "{word}: {effects:?}");
            assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
        }
        // A refused command is said in a short notice (09-29 R52), never
        // left unanswered.
        let effects = e
            .handle(&reply(3, member(ADMIN), "/ban", post(7, target, "hi")), AT)
            .await?;
        assert!(texts(&effects).contains(refusal), "{effects:?}");
        assert!(!punished(&effects), "{effects:?}");
        assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
    }
    // By number, as when replied to.
    for (target, refusal) in [
        (ANONYMOUS_ADMIN, "不能對匿名管理員執行此操作"),
        (TELEGRAM, "不能對 Telegram 系統帳號執行此操作"),
    ] {
        for command in ["/ban", "/mute", "/kick"] {
            let effects = e
                .handle(&said(5, member(ADMIN), &format!("{command} {target}")), AT)
                .await?;
            assert!(
                texts(&effects).contains(refusal) && !punished(&effects),
                "{command} {target}: {effects:?}"
            );
        }
    }
    // Named by a mention, the shared accounts are nobody in particular too.
    for (name, id) in [
        ("GroupAnonymousBot", ANONYMOUS_ADMIN),
        ("Telegram", TELEGRAM),
    ] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(
                json!({"id":id,"is_bot":true,"first_name":"X","username":name}),
            )?,
        )
        .await?;
        let effects = e
            .handle(&mentioning(4, member(ADMIN), &format!("封 @{name}")), AT)
            .await?;
        assert!(!punished(&effects) && !effects.is_empty(), "{effects:?}");
    }
    nothing_recorded(&e).await?;
    Ok(())
}

// ---- the whitelist ---------------------------------------------------------------

#[tokio::test]
async fn channels_and_shared_accounts_cannot_be_whitelisted() -> Result<()> {
    let (e, _) = setup().await?;
    // Replies: a channel identity is left alone, the shared identities are
    // explained; nothing is listed.
    for (id, target) in [(1, channel(CHANNEL, "Our News")), (2, automatic_forward())] {
        for word in ["加白", "移白"] {
            let effects = e
                .handle(
                    &reply(id, member(OWNER), word, post(7, target.clone(), "hi")),
                    AT,
                )
                .await?;
            assert!(effects.is_empty(), "{word}: {effects:?}");
        }
    }
    for (id, target, reason) in [
        (3, anonymous(), "匿名管理員無法單獨加白"),
        (4, service(), "Telegram 系統帳號"),
    ] {
        let effects = e
            .handle(&reply(id, member(OWNER), "加白", post(8, target, "hi")), AT)
            .await?;
        assert!(texts(&effects).contains(reason), "{effects:?}");
    }
    nothing_recorded(&e).await?;
    // The settings page takes members' ids only.
    let field = format!("f:{CHAT}:cleanup:whitelist");
    for (id, list, refusal) in [
        (10, "42\n777000", "Telegram 共用帳號"),
        (12, "42\n136817688", "Telegram 共用帳號"),
        (14, "42\n1087968824", "Telegram 共用帳號"),
        (16, "42\n-1002222333444", "白名單只能放使用者編號"),
    ] {
        e.handle(&private_click(id, OWNER, &field), AT).await?;
        let error = e
            .handle(&private_said(id + 1, OWNER, list), AT)
            .await
            .expect_err("refused");
        assert!(
            editor::error_text(&error, "zh-TW")
                .unwrap_or_default()
                .contains(refusal),
            "{list}: {error}"
        );
        assert!(whitelist(&e).await?.is_empty());
    }
    e.handle(&private_click(20, OWNER, &field), AT).await?;
    e.handle(&private_said(21, OWNER, "42\n43"), AT).await?;
    assert_eq!(whitelist(&e).await?, vec![42, 43]);
    // A 777000 listed before 09-28 may stay when the list is saved again.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            whitelist: vec![TELEGRAM, 42],
            ..Default::default()
        },
    )
    .await?;
    e.handle(&private_click(22, OWNER, &field), AT).await?;
    e.handle(&private_said(23, OWNER, "777000\n42\n43"), AT)
        .await?;
    assert_eq!(whitelist(&e).await?, vec![TELEGRAM, 42, 43]);
    Ok(())
}

#[tokio::test]
async fn stale_service_accounts_in_the_whitelist_exempt_nobody() -> Result<()> {
    let (e, _) = setup().await?;
    // Listed before 09-28: the shared accounts, which used to exempt every
    // channel identity or every anonymous administrator.
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            links: true,
            after: 0,
            whitelist: vec![CHANNEL_BOT, ANONYMOUS_ADMIN],
            ..Default::default()
        },
    )
    .await?;
    e.handle(
        &said(1, channel(CHANNEL, "News"), "see https://example.com"),
        AT,
    )
    .await?;
    e.handle(&said(2, anonymous(), "see https://example.com"), AT)
        .await?;
    // The channel identity's link goes: its stale entry exempts nobody. The
    // anonymous administrator's stays, as any administrator's does since
    // 10-10 (the cleanup passes administrators by), whatever is listed.
    assert_eq!(deletions(&e).await?, vec![1]);
    Ok(())
}

#[tokio::test]
async fn a_listed_telegram_account_still_exempts_the_linked_channels_forwards() -> Result<()> {
    let (e, _) = setup().await?;
    // Before 09-28, replying 加白 to the linked channel's automatic forward
    // listed its sender, Telegram's 777000: those forwards stay exempt, and
    // only they (not every channel identity).
    e.db.put_settings(
        &e.scope(CHAT),
        "cleanup",
        &CleanupSettings {
            links: true,
            after: 0,
            whitelist: vec![TELEGRAM],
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
        &said(1, automatic_forward(), "new post https://example.com"),
        AT,
    )
    .await?;
    e.handle(
        &said(2, channel(CHANNEL, "News"), "see https://example.com"),
        AT,
    )
    .await?;
    assert_eq!(deletions(&e).await?, vec![2]);
    Ok(())
}

// ---- anonymous administrators ----------------------------------------------------

#[tokio::test]
async fn anonymous_admin_words_get_a_short_hint_and_are_not_run() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    e.db.put_settings(
        &scope,
        "toggle",
        &json!({"enabled":true,"open_word":"开群","close_word":"关群"}),
    )
    .await?;
    let target = || post(7, member(MEMBER), "spam");
    let words = vec![
        reply(1, anonymous(), "警告", target()),
        reply(2, anonymous(), "封", target()),
        reply(3, anonymous(), "解", target()),
        reply(4, anonymous(), "咬他", target()),
        reply(5, anonymous(), "加白", target()),
        reply(6, anonymous(), "移白", target()),
        mentioning(7, anonymous(), "警告 @someone_else"),
        mentioning(8, anonymous(), "封 @someone_else 广告"),
        said(9, anonymous(), "开门"),
        said(10, anonymous(), "开门 2h"),
        said(11, anonymous(), "关门"),
        said(12, anonymous(), "开群"),
        said(13, anonymous(), "关群"),
        said(14, anonymous(), "测 加我微信"),
        said(15, anonymous(), "测挂"),
        said(16, anonymous(), &format!("/ban {MEMBER}")),
        said(17, anonymous(), &format!("/mute {MEMBER} 1h")),
        said(18, anonymous(), &format!("/unmute {MEMBER}")),
        said(19, anonymous(), &format!("/unban {MEMBER}")),
        said(20, anonymous(), &format!("/kick@test_bot {MEMBER}")),
        reply(21, anonymous(), "/ban", target()),
        reply(22, anonymous(), "禁100", target()),
        said(23, anonymous(), "/lottery"),
        // 「测」 answering a message already deleted (補五十二).
        update({
            let mut message = post(24, anonymous(), "测");
            message["message_thread_id"] = json!(7);
            message
        }),
    ];
    // Each in its own 15-second window: each gets its hint, nothing is run.
    for (n, word) in words.iter().enumerate() {
        let at = AT + 15 * n as i64;
        let effects = e.handle(word, at).await?;
        assert!(effects.is_empty(), "{word:?}: {effects:?}");
        assert_eq!(hints(&e).await?.len(), n + 1, "{word:?}");
    }
    nothing_recorded(&e).await?;
    let block: LinkBlockSettings = e.db.settings(&scope, "linkblock").await?;
    assert_eq!(block.open_until, 0);
    // Only hints were queued: no ban, no mute, no open or closed group.
    for (id, _, body) in jobs(&e).await? {
        assert!(id.contains(":anonhint:"), "{id}: {body}");
    }
    // The hint: short, in the deployment's language, no button, gone in 15 seconds.
    let hint = &hints(&e).await?[0];
    assert_eq!(hint["method"], "sendMessage");
    assert_eq!(hint["body"]["chat_id"], CHAT);
    assert_eq!(hint["body"]["text"], HINT);
    assert!(hint["body"].get("reply_markup").is_none());
    assert_eq!(hint["body"]["_after_send"]["delete_after"], 15);
    // Ordinary chat from an anonymous administrator gets no hint.
    let before = hints(&e).await?.len();
    for (id, text) in [(40, "good morning"), (41, "封"), (42, "警告大家别刷屏")] {
        e.handle(&said(id, anonymous(), text), AT + 1000).await?;
    }
    assert_eq!(hints(&e).await?.len(), before);
    Ok(())
}

#[tokio::test]
async fn a_burst_of_anonymous_words_gets_one_hint_that_deletes_itself() -> Result<()> {
    let (e, api) = setup().await?;
    // Three words within 15 seconds: one hint.
    for (id, at) in [(1, AT), (2, AT + 5), (3, AT + 14)] {
        let word = reply(id, anonymous(), "封", post(7, member(MEMBER), "spam"));
        e.db.receive(&e.tenant, &word).await?;
        e.process(&word, at).await?;
    }
    assert_eq!(hints(&e).await?.len(), 1);
    drain(&e).await?;
    let sent = api.calls("sendMessage");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["text"], HINT);
    assert!(api.calls("banChatMember").is_empty());
    // Deleted 15 seconds after it was sent.
    let deletion = jobs(&e)
        .await?
        .into_iter()
        .find(|(_, _, body)| body["method"] == "deleteMessages")
        .expect("the hint deletes itself");
    assert_eq!(deletion.1, AT + 15);
    assert_eq!(deletion.2["body"]["message_ids"], json!([900]));
    // The next window gets the next hint.
    let word = reply(4, anonymous(), "封", post(7, member(MEMBER), "spam"));
    e.handle(&word, AT + 15).await?;
    assert_eq!(hints(&e).await?.len(), 2);
    nothing_recorded(&e).await?;
    Ok(())
}

#[tokio::test]
async fn anonymous_admin_messages_skip_member_rules_and_the_cleanup() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "words",
        &json!({"enabled":true,"words":["badword"],"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    e.db.put_settings(
        &scope,
        "spam",
        &json!({"enabled":true,"links":true,"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    // Treated as an administrator: no banned-word or anti-spam penalty.
    let effects = e.handle(&said(1, anonymous(), "badword here"), AT).await?;
    assert!(!punished(&effects) && effects.is_empty(), "{effects:?}");
    // A member saying the same is punished (the rules are on).
    let effects = e.handle(&said(2, member(MEMBER), "badword"), AT).await?;
    assert!(punished(&effects));
    // Media and link cleanup passes administrators by too (10-10: 「管理員…
    // 理論上就是該豁免一切預設限制」; it removed theirs before), the
    // anonymous ones included.
    e.db.put_settings(
        &scope,
        "cleanup",
        &CleanupSettings {
            links: true,
            after: 0,
            ..Default::default()
        },
    )
    .await?;
    let effects = e
        .handle(&said(3, anonymous(), "see https://example.com"), AT)
        .await?;
    assert!(!punished(&effects));
    assert!(deletions(&e).await?.is_empty());
    // A member's link goes.
    e.handle(&said(4, member(MEMBER), "see https://example.com"), AT)
        .await?;
    assert_eq!(deletions(&e).await?, vec![4]);
    Ok(())
}

#[tokio::test]
async fn an_anonymous_administrators_list_command_is_sent_to_the_private_panel() -> Result<()> {
    // The commands that act on a member get the hint above (anonymity off,
    // send again). The others only whoever operates the bot uses (10-01):
    // nobody in particular sent it, so they are told where to go.
    let (e, _) = setup().await?;
    let effects = e.handle(&said(90, anonymous(), "/addadmin 10"), AT).await?;
    assert!(
        texts(&effects).contains("匿名管理員無法在群裡使用指令"),
        "{effects:?}"
    );
    Ok(())
}
