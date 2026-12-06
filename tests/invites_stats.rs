//! New features approved 09-26 (batch two): 邀請連結 (/link, first-join-only
//! counting, invite points, 閃退屏蔽 taking them back) and 統計 (the report
//! page and the group commands), after reference screenshots 01.13.12 and
//! 01.12.29.
use anyhow::Result;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    engagement::{invites, points, stats::Report},
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    bot: Mutex<Value>,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            bot: Mutex::new(json!({"status":"administrator","user":{"id":BOT},
                "can_delete_messages":true,"can_restrict_members":true,
                "can_invite_users":true,"can_pin_messages":true})),
        }
    }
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
                Some(BOT) => self.bot.lock().unwrap().clone(),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群",
                "permissions":{"can_send_messages":true}}),
            "createChatInviteLink" => json!({
                "invite_link": format!("https://t.me/+{}", body["name"].as_str().unwrap_or("x")),
                "creator": {"id":BOT,"is_bot":true,"first_name":"B"},
                "name": body["name"], "creates_join_request": false,
                "is_primary": false, "is_revoked": false}),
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
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    // The owner reads Simplified Chinese.
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn user(id: i64, first: &str) -> Value {
    json!({"id":id,"is_bot":false,"first_name":first})
}
/// A member update: `id` goes from `old` to `new`, optionally through a link.
fn member_change(
    update: i64,
    who: Value,
    old: &str,
    new: &str,
    date: i64,
    link: Option<&str>,
) -> Update {
    let mut change = json!({
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":who.clone(),"date":date,
        "old_chat_member":{"status":old,"user":who.clone()},
        "new_chat_member":{"status":new,"user":who}});
    if let Some(link) = link {
        change["invite_link"] = json!({"invite_link":link,"name":"x","creates_join_request":false,
            "is_primary":false,"is_revoked":false,"creator":{"id":BOT,"is_bot":true,"first_name":"B"}});
    }
    serde_json::from_value(json!({"update_id":update,"chat_member":change})).unwrap()
}
fn post(id: i64, from: Value, text: &str, date: i64) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"message":{"message_id":id,"date":date,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},"from":from,"text":text}}),
    )
    .unwrap()
}
fn click(id: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
fn sent_text(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter(|e| e.method == "sendMessage")
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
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
async fn enable(e: &Engine, notify: bool, per_invite: i64) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "invite",
        &json!({"enabled":true,"notify":notify}),
    )
    .await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &json!({"enabled":true,"invite_points":per_invite,"message_points":0}),
    )
    .await
}
/// A newcomer joins through `link` and, when `stay` is false, leaves again.
async fn arrive(e: &Engine, id: i64, at: i64, link: &str) -> Result<Vec<Effect>> {
    e.handle(
        &member_change(id * 10, user(id, "New"), "left", "member", at, Some(link)),
        at,
    )
    .await
}
async fn leave(e: &Engine, id: i64, at: i64) -> Result<Vec<Effect>> {
    e.handle(
        &member_change(id * 10 + 1, user(id, "New"), "member", "left", at, None),
        at,
    )
    .await
}

#[tokio::test]
async fn a_member_gets_one_link_and_only_first_joins_through_it_count() -> Result<()> {
    let (e, api) = setup().await?;
    // Off: /link says so.
    let effects = e
        .handle(&post(1, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    assert!(sent_text(&effects).contains("尚未開啟邀請連結"));
    enable(&e, true, 5).await?;
    let effects = e
        .handle(&post(2, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    let reply = sent_text(&effects);
    assert!(
        reply.contains("https://t.me/+u42") && reply.contains("已邀請: 0"),
        "{reply}"
    );
    assert_eq!(api.count("createChatInviteLink"), 1);
    // The reply goes after five minutes; the command itself goes at once.
    let reply = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert_eq!(reply.body["_after_send"]["delete_after"], 300);
    assert!(effects.iter().any(|x| x.method == "deleteMessage"));
    // The same link next time.
    e.handle(&post(3, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    assert_eq!(api.count("createChatInviteLink"), 1);
    let scope = e.scope(CHAT);
    // A newcomer through the link counts, earns the owner 5 points and is
    // announced.
    arrive(&e, 501, AT + 10, "https://t.me/+u42").await?;
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 1);
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 5);
    let notices: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:invited:{CHAT}:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(notices, 1);
    // Leaving and coming back through the link again: not a new invite.
    leave(&e, 501, AT + 7200).await?;
    arrive(&e, 501, AT + 7300, "https://t.me/+u42").await?;
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 1);
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 5);
    // Someone who has posted here before is no newcomer either.
    e.handle(&post(4, user(502, "Old"), "hi", AT - 500), AT - 500)
        .await?;
    arrive(&e, 502, AT + 20, "https://t.me/+u42").await?;
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 1);
    // Nor can members invite themselves, and unknown links count for nobody.
    arrive(&e, 503, AT + 30, "https://t.me/+somebody_else").await?;
    assert_eq!(invites::summary(&e.db, &scope).await?, (1, 1));
    let effects = e
        .handle(&post(5, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    assert!(sent_text(&effects).contains("已邀請: 1"));
    Ok(())
}

#[tokio::test]
async fn a_full_link_is_replaced_and_formula_like_names_export_as_text() -> Result<()> {
    let (e, api) = setup().await?;
    enable(&e, false, 0).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "invite",
        &json!({"enabled":true,"member_limit":1}),
    )
    .await?;
    e.handle(&post(1, user(MEMBER, "=HYPERLINK(1)"), "/link", AT), AT)
        .await?;
    arrive(&e, 551, AT + 10, "https://t.me/+u42").await?;
    // One member used it up: the next /link makes a new one.
    e.handle(
        &post(2, user(MEMBER, "=HYPERLINK(1)"), "/link", AT + 20),
        AT + 20,
    )
    .await?;
    assert_eq!(api.count("createChatInviteLink"), 2);
    let csv = invites::export(&e.db, &e.scope(CHAT)).await?;
    assert!(csv.contains("42,\"'=HYPERLINK(1)\",,1"), "{csv}");
    Ok(())
}

#[tokio::test]
async fn a_quick_leave_takes_the_invite_and_its_points_back() -> Result<()> {
    let (e, _) = setup().await?;
    enable(&e, false, 5).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "quickleave",
        &json!({"enabled":true,"minutes":5,"deduct_invites":true}),
    )
    .await?;
    e.handle(&post(1, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    let scope = e.scope(CHAT);
    arrive(&e, 601, AT + 10, "https://t.me/+u42").await?;
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 5);
    // Gone within five minutes: banned, the invite stops counting, the points
    // go back.
    let effects = leave(&e, 601, AT + 70).await?;
    assert!(effects.iter().any(|x| x.method == "banChatMember"));
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 0);
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 0);
    Ok(())
}

#[tokio::test]
async fn invite_points_stop_at_the_daily_limit() -> Result<()> {
    let (e, _) = setup().await?;
    // The limit counts rewards given today by the clock.
    let now = chrono::Utc::now().timestamp();
    enable(&e, false, 5).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &json!({"enabled":true,"invite_points":5,"invite_daily_limit":1,"message_points":0,
            "timezone":"UTC"}),
    )
    .await?;
    e.handle(&post(1, user(MEMBER, "Alice"), "/link", now), now)
        .await?;
    arrive(&e, 701, now, "https://t.me/+u42").await?;
    arrive(&e, 702, now, "https://t.me/+u42").await?;
    let scope = e.scope(CHAT);
    // Both count; only the first is rewarded today.
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 2);
    assert_eq!(points::balance(&e.db, &scope, MEMBER).await?, 5);
    Ok(())
}

#[tokio::test]
async fn reports_rank_members_count_days_and_leave_out_service_accounts() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "stats", &json!({"timezone":"UTC"}))
        .await?;
    let bot = json!({"id":555,"is_bot":true,"first_name":"OtherBot"});
    let mut id = 1;
    let mut say = |from: Value, at: i64| {
        id += 1;
        post(id, from, "hello", at)
    };
    for update in [
        say(user(MEMBER, "Alice"), AT),
        say(user(MEMBER, "Alice"), AT),
        say(user(MEMBER, "Alice"), AT),
        say(user(43, "Bob"), AT),
        say(
            json!({"id":777000,"is_bot":false,"first_name":"Telegram"}),
            AT,
        ),
        say(bot.clone(), AT),
        // Two days back.
        say(user(43, "Bob"), AT - 2 * 86_400),
    ] {
        let at = update.message().unwrap().date;
        e.handle(&update, at).await?;
    }
    let today = e
        .stats_report(CHAT, Report::SpeechToday, "zh-TW", AT)
        .await?;
    assert!(today.contains("🥇 Alice — 3 條"), "{today}");
    assert!(today.contains("🥈 Bob — 1 條"), "{today}");
    assert!(
        !today.contains("Telegram") && !today.contains("OtherBot"),
        "{today}"
    );
    assert!(today.contains("合計: 4 條"), "{today}");
    let week = e
        .stats_report(CHAT, Report::SpeechWeek, "zh-TW", AT)
        .await?;
    assert!(
        week.contains("🥇 Alice — 3 條") && week.contains("🥈 Bob — 2 條"),
        "{week}"
    );
    let days = e
        .stats_report(CHAT, Report::SpeechDays, "zh-TW", AT)
        .await?;
    assert!(days.contains("7日合計: 5 條"), "{days}");
    // Joins and leaves, today.
    e.handle(
        &member_change(90, user(801, "Carol"), "left", "member", AT, None),
        AT,
    )
    .await?;
    e.handle(
        &member_change(91, user(802, "Dan"), "left", "member", AT, None),
        AT,
    )
    .await?;
    e.handle(
        &member_change(92, user(802, "Dan"), "member", "left", AT + 60, None),
        AT + 60,
    )
    .await?;
    let moves = e
        .stats_report(CHAT, Report::MembersToday, "zh-TW", AT + 120)
        .await?;
    assert!(moves.contains("進群: 2 人　退群: 1 人"), "{moves}");
    assert!(
        moves.contains("➖ Dan") && moves.contains("➕ Carol"),
        "{moves}"
    );
    let member_days = e
        .stats_report(CHAT, Report::MemberDays, "zh-TW", AT + 120)
        .await?;
    assert!(member_days.contains("7日合計: ➕2　➖1"), "{member_days}");
    // The group commands answer in the group; members may be kept out.
    // (The command is a message too: Bob's second today.)
    let effects = e
        .handle(&post(50, user(43, "Bob"), "/stat", AT), AT)
        .await?;
    assert!(
        sent_text(&effects).contains("今日: 2 條"),
        "{}",
        sent_text(&effects)
    );
    e.db.put_settings(
        &e.scope(CHAT),
        "stats",
        &json!({"timezone":"UTC","members_query":false}),
    )
    .await?;
    let effects = e
        .handle(&post(51, user(43, "Bob"), "/stats", AT), AT)
        .await?;
    assert!(sent_text(&effects).is_empty());
    Ok(())
}

#[tokio::test]
async fn pages_follow_the_reference_and_invite_data_can_be_exported_cleared_and_reset() -> Result<()>
{
    let (e, api) = setup().await?;
    // The main panel offers both entries.
    let panel = e.handle(&click(1, &format!("manage:{CHAT}")), AT).await?;
    let buttons = screen(&panel).body["reply_markup"].to_string();
    assert!(
        buttons.contains(&format!("st:{CHAT}")) && buttons.contains(&format!("m:{CHAT}:invite"))
    );
    // The statistics page: every report, the settings and home.
    let hub = e.handle(&click(2, &format!("st:{CHAT}")), AT).await?;
    let buttons = screen(&hub).body["reply_markup"].to_string();
    for report in ["sd", "sw", "sx", "sm", "id", "ix", "md", "mx"] {
        assert!(buttons.contains(&format!("st:{CHAT}:{report}")), "{report}");
    }
    assert!(buttons.contains("发言统计") && buttons.contains(&format!("m:{CHAT}:stats")));
    let report = e.handle(&click(3, &format!("st:{CHAT}:sd")), AT).await?;
    assert!(
        screen(&report).body["text"]
            .as_str()
            .unwrap()
            .contains("今日发言排名")
    );
    let settings = e.handle(&click(4, &format!("m:{CHAT}:stats")), AT).await?;
    let text = screen(&settings).body["text"].as_str().unwrap().to_owned();
    // The deployment's timezone unless the group chose one (09-29; the
    // tests run without GOUER_DEFAULT_TIMEZONE, so Asia/Taipei).
    assert!(
        text.contains(&format!(
            "统计时区: {}",
            gouer::bot::lang::default_timezone()
        )) && text.contains("/invite_rank"),
        "{text}"
    );
    // 邀請連結: switching on needs the bot's invite right.
    *api.bot.lock().unwrap() =
        json!({"status":"administrator","user":{"id":BOT},"can_delete_messages":true});
    e.handle(&click(5, &format!("s:{CHAT}:invite:enabled:true")), AT)
        .await
        .ok();
    let stored: Value = e.db.settings(&e.scope(CHAT), "invite").await?;
    assert_ne!(stored["enabled"], true);
    *api.bot.lock().unwrap() = json!({"status":"administrator","user":{"id":BOT},
        "can_delete_messages":true,"can_invite_users":true});
    e.handle(&click(6, &format!("s:{CHAT}:invite:enabled:true")), AT)
        .await?;
    let stored: Value = e.db.settings(&e.scope(CHAT), "invite").await?;
    assert_eq!(stored["enabled"], true);
    e.handle(&post(7, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    arrive(&e, 901, AT + 10, "https://t.me/+u42").await?;
    let page = e.handle(&click(8, &format!("m:{CHAT}:invite")), AT).await?;
    let text = screen(&page).body["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("防作弊") && text.contains("已生成链接数: 1"),
        "{text}"
    );
    assert!(text.contains("总邀请人数: 1"), "{text}");
    let buttons = screen(&page).body["reply_markup"].to_string();
    for data in ["invexp", "invclr", "invrst", "manage"] {
        assert!(buttons.contains(&format!("{data}:{CHAT}")), "{data}");
    }
    // Export: a CSV to the admin.
    let effects = e.handle(&click(9, &format!("invexp:{CHAT}")), AT).await?;
    let file = effects
        .iter()
        .find(|x| x.method == "sendDocument")
        .expect("a file");
    assert_eq!(file.body["chat_id"], OWNER);
    let csv =
        String::from_utf8(STANDARD.decode(file.body["_upload"]["base64"].as_str().unwrap())?)?;
    assert!(
        csv.contains("inviter_id,name,username,invites") && csv.contains("42,\"Alice\",,1"),
        "{csv}"
    );
    // Clearing asks first, then zeroes the counts.
    let effects = e.handle(&click(10, &format!("invclr:{CHAT}")), AT).await?;
    assert!(
        screen(&effects).body["reply_markup"]
            .to_string()
            .contains(&format!("invclr:{CHAT}:yes"))
    );
    let scope = e.scope(CHAT);
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 1);
    e.handle(&click(11, &format!("invclr:{CHAT}:yes")), AT)
        .await?;
    assert_eq!(invites::invited(&e.db, &scope, MEMBER).await?, 0);
    // Resetting forgets the links and has the platform revoke them.
    e.handle(&click(12, &format!("invrst:{CHAT}:yes")), AT)
        .await?;
    assert_eq!(invites::summary(&e.db, &scope).await?.0, 0);
    let revoked: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:invrevoke:%", e.tenant))
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(revoked.len(), 1);
    assert!(revoked[0].contains("revokeChatInviteLink") && revoked[0].contains("+u42"));
    Ok(())
}

#[test]
fn scoped_access_lets_invite_links_through_only_for_the_allowed_group() {
    let access = Access::restricted([CHAT], [MEMBER]).unwrap();
    assert!(access.request("createChatInviteLink", &json!({"chat_id":CHAT,"name":"u1"})));
    assert!(access.request(
        "revokeChatInviteLink",
        &json!({"chat_id":CHAT,"invite_link":"x"})
    ));
    assert!(!access.request(
        "createChatInviteLink",
        &json!({"chat_id":-2002,"name":"u1"})
    ));
}

/// 自動刪除's 邀請連結訊息 (10-01): on by default, /link's answer goes after
/// five minutes or the time typed on the page; turned off, it stays.
#[tokio::test]
async fn the_invite_link_reply_follows_the_auto_delete_switch() -> Result<()> {
    let (e, _api) = setup().await?;
    enable(&e, false, 0).await?;
    let effects = e
        .handle(&post(1, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    let reply = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert_eq!(reply.body["_after_send"]["delete_after"], 300);
    // The page shows the switch below 修改名称, on.
    let page = e.handle(&click(2, &format!("m:{CHAT}:delete")), AT).await?;
    let page = screen(&page);
    let text = page.body["text"].as_str().unwrap_or_default();
    assert!(text.contains("邀请链接消息: ✅（5 分后删除）"), "{text}");
    let labels: Vec<String> = page.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[0]["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    let title = labels.iter().position(|l| l.contains("修改名称")).unwrap();
    assert!(labels[title + 1].contains("邀请链接消息"), "{labels:?}");
    // The time is typed to the second: 1分30秒 is 90 seconds.
    let asked = e
        .handle(&click(3, &format!("f:{CHAT}:delete:invite_link_after")), AT)
        .await?;
    let asked = screen(&asked).body["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(asked.contains("/link 的回复发出后多久删除"), "{asked}");
    let typed: Update = serde_json::from_value(json!({"update_id":4,"message":{"message_id":4,
        "date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":OWNER,"is_bot":false,"first_name":"O"},"text":"1分30秒"}}))?;
    e.handle(&typed, AT).await?;
    let effects = e
        .handle(&post(5, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    let reply = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert_eq!(reply.body["_after_send"]["delete_after"], 90);
    let again = e.handle(&click(6, &format!("m:{CHAT}:delete")), AT).await?;
    let text = screen(&again).body["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        text.contains("邀请链接消息: ✅（1 分 30 秒后删除）"),
        "{text}"
    );
    // Off: the answer stays.
    let off = page.body["reply_markup"]["inline_keyboard"][title + 1][2]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    e.handle(&click(7, &off), AT).await?;
    let effects = e
        .handle(&post(8, user(MEMBER, "Alice"), "/link", AT), AT)
        .await?;
    let reply = effects.iter().find(|x| x.method == "sendMessage").unwrap();
    assert!(reply.body.get("_after_send").is_none(), "{:?}", reply.body);
    Ok(())
}
