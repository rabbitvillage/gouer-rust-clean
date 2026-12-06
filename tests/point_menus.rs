use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::migration,
    db::Database,
    engagement::{point_adjustments as adjustments, points},
    model::{Effect, Update, User},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
#[derive(Default)]
struct Api {
    members: Mutex<HashMap<(i64, i64), Value>>,
    calls: Mutex<Vec<String>>,
}
impl Api {
    fn member(&self, chat: i64, user: i64, status: &str) {
        self.members.lock().unwrap().insert(
            (chat, user),
            json!({"status":status,"user":{"id":user,"first_name":"Member"}}),
        );
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls.lock().unwrap().push(method.into());
        Ok(match method {
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"Points <A&B>"}),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":2}}]),
            "getChatMemberCount" => json!(5),
            "getChatMember" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let user = body["user_id"].as_i64().unwrap();
                self.members.lock().unwrap().get(&(chat,user)).cloned().unwrap_or_else(||json!({"status":if user==2{"creator"}else if matches!(user,3|99){"administrator"}else{"member"},"can_restrict_members":true,"user":{"id":user,"first_name":"<兔&子>"}}))
            }
            _ => panic!("points menus must not call platform mutations: {method}"),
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
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: someone who is
/// in none of the groups here (人群權限分組, 10-10). The group's creator 2
/// and its administrator 3 are on the bot's 授權名單, so what they may do
/// rests on the platform's record of them (第四組), as these tests take it
/// away.
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "900") });
}
async fn setup() -> Result<(Engine, Arc<Api>)> {
    setup_url(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
        .await
}
async fn setup_url(url: &str) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let db = Database::connect(url).await?;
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
    // The creator 2 and the administrator 3 manage the group: both on the
    // bot's 授權名單.
    for listed in [2, 3] {
        gouer::bot::operators::add(&e.db, &e.tenant, listed, 900, 0).await?;
    }
    e.bind(CHAT, 2).await?;
    // Points are changed only while the group has them on (09-29 R63).
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &points::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    Ok((e, api))
}
fn callback(data: &str, actor: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb-{id}"),"from":{"id":actor,"first_name":"Admin"},"message":{"message_id":11,"date":AT,"chat":{"id":actor,"type":"private"},"from":{"id":99,"is_bot":true},"text":"Old menu"},"data":data}})).unwrap()
}
fn input(text: &str, actor: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":actor,"type":"private"},"from":{"id":actor,"first_name":"Admin"},"text":text}})).unwrap()
}
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .find(|e| e.body.get("reply_markup").is_some())
        .unwrap()
}
fn buttons(panel: &Effect) -> Vec<&Value> {
    panel.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .collect()
}
async fn proposal(e: &Engine, delta: i64, actor: i64, id: i64) -> Result<adjustments::Adjustment> {
    let effects = e
        .handle(
            &callback(&format!("ptdelta:{CHAT}:7:{delta}"), actor, id),
            AT,
        )
        .await?;
    let data = buttons(screen(&effects))
        .into_iter()
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|s| s.starts_with("ptconfirm:"))
        })
        .unwrap();
    adjustments::get(&e.db, &e.tenant, data.split_once(':').unwrap().1).await
}
async fn balance(e: &Engine) -> Result<i64> {
    points::balance(&e.db, &e.scope(CHAT), 7).await
}
async fn entries(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM point_entries WHERE tenant=? AND reason='admin_ui'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}
async fn confirm(e: &Engine, item: &adjustments::Adjustment, id: i64) -> Result<Vec<Effect>> {
    e.handle(
        &callback(&format!("ptconfirm:{}", item.id), item.actor, id),
        AT + 1,
    )
    .await
}

#[tokio::test]
async fn settings_member_panels_and_ranking_expose_real_three_language_point_navigation()
-> Result<()> {
    let (e, api) = setup().await?;
    for user in 7..30 {
        points::adjust(
            &e.db,
            &e.scope(CHAT),
            user,
            100 - user,
            &format!("seed:{user}"),
            "admin",
        )
        .await?;
        e.db.save_user(
            &e.tenant,
            &User {
                id: user,
                first_name: format!("<User {user}>"),
                ..Default::default()
            },
        )
        .await?;
    }
    points::adjust(&e.db, &e.scope(-9999), 60, 999999, "seed", "admin").await?;
    e.handle(&callback(&format!("pt:{CHAT}"), 2, 1), AT).await?;
    for lang in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, lang, "Asia/Taipei")
            .await?;
        for data in [
            format!("pt:{CHAT}"),
            format!("ptuser:{CHAT}:7"),
            format!("m:{CHAT}:points"),
            format!("member:{CHAT}:7"),
            format!("ptself:{CHAT}"),
        ] {
            let effects = e.handle(&callback(&data, 2, 2), AT).await?;
            assert_eq!(screen(&effects).method, "editMessageText");
            assert!(
                !screen(&effects).body.to_string().contains('…'),
                "{lang}: {data}"
            );
            for button in buttons(screen(&effects)) {
                assert!(button["callback_data"].as_str().unwrap().len() <= 64);
            }
        }
    }
    let effects = e
        .handle(&callback(&format!("ptrank:{CHAT}"), 2, 3), AT)
        .await?;
    let text = screen(&effects).body["text"].as_str().unwrap();
    assert!(text.contains("&lt;User 7&gt;"));
    assert!(text.contains("20. &lt;User 26&gt;"));
    assert!(!text.contains("User 27"));
    assert!(!text.contains("999999"));
    assert_eq!(entries(&e).await?, 0);
    assert!(
        api.calls
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("get"))
    );
    Ok(())
}
#[tokio::test]
async fn confirmed_adjustment_uses_latest_balance_and_is_atomic_under_duplicate_clicks()
-> Result<()> {
    let (e, _) = setup().await?;
    let item = proposal(&e, 50, 2, 1).await?;
    assert_eq!(balance(&e).await?, 0);
    assert_eq!(item.before, 0);
    points::adjust(&e.db, &e.scope(CHAT), 7, 7, "arrival", "message").await?;
    let (a, b) = tokio::join!(confirm(&e, &item, 2), confirm(&e, &item, 3));
    a?;
    b?;
    assert_eq!(balance(&e).await?, 57);
    assert_eq!(entries(&e).await?, 1);
    let receipt = adjustments::get(&e.db, &e.tenant, &item.id).await?;
    assert_eq!(receipt.before, 7);
    assert_eq!(receipt.result, 57);
    assert_eq!(receipt.state, "done");
    confirm(&e, &item, 4).await?;
    assert_eq!(balance(&e).await?, 57);
    let audit: i64 = sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='point_adjustment_confirmed'",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(audit, 1);
    Ok(())
}
#[tokio::test]
async fn insufficient_balance_invalid_amounts_cancel_and_expiry_leave_the_ledger_unchanged()
-> Result<()> {
    let (e, _) = setup().await?;
    for delta in [0, 1_000_000_001, i64::MIN] {
        assert!(proposal(&e, delta, 2, 1).await.is_err());
    }
    let debit = proposal(&e, -10, 2, 2).await?;
    assert!(confirm(&e, &debit, 3).await.is_err());
    assert_eq!(balance(&e).await?, 0);
    assert_eq!(entries(&e).await?, 0);
    assert_eq!(
        adjustments::get(&e.db, &e.tenant, &debit.id).await?.state,
        "pending"
    );
    let cancelled = proposal(&e, 10, 2, 4).await?;
    e.handle(
        &callback(&format!("ptcancel:{}", cancelled.id), 2, 5),
        AT + 1,
    )
    .await?;
    assert!(confirm(&e, &cancelled, 6).await.is_err());
    let expired = proposal(&e, 20, 2, 7).await?;
    assert!(
        e.handle(
            &callback(&format!("ptconfirm:{}", expired.id), 2, 8),
            AT + 300
        )
        .await
        .is_err()
    );
    points::adjust(&e.db, &e.scope(CHAT), 7, 15, "seed", "admin").await?;
    confirm(&e, &debit, 9).await?;
    assert_eq!(balance(&e).await?, 5);
    assert_eq!(entries(&e).await?, 1);
    Ok(())
}
#[tokio::test]
async fn pending_point_actions_recheck_actor_policy_tenant_scope_and_originating_group()
-> Result<()> {
    for case in 0..6 {
        let (mut e, api) = setup().await?;
        let item = proposal(&e, 50, 3, 1).await?;
        let mut update = callback(&format!("ptconfirm:{}", item.id), 3, 2);
        match case {
            // Gone from the group (someone listed operates only while in it).
            0 => api.member(CHAT, 3, "left"),
            // Taken off 授權名單 by the owner (1.1).
            1 => {
                gouer::bot::operators::remove(&e.db, &e.tenant, 3).await?;
            }
            2 => e.access = Access::restricted([-9999], [3])?,
            3 => update.callback_query.as_mut().unwrap().from.id = 2,
            4 => e.tenant = uuid::Uuid::new_v4().simple().to_string(),
            _ => {
                update
                    .callback_query
                    .as_mut()
                    .unwrap()
                    .message
                    .as_mut()
                    .unwrap()
                    .chat = serde_json::from_value(json!({"id":CHAT-1,"type":"supergroup"}))?
            }
        }
        assert!(e.handle(&update, AT + 1).await.is_err(), "case {case}");
        assert_eq!(entries(&e).await?, 0);
        assert_eq!(balance(&e).await?, 0);
    }
    Ok(())
}
#[tokio::test]
async fn member_lookup_signed_input_presets_and_navigation_preserve_input_rules() -> Result<()> {
    let (e, api) = setup().await?;
    let mut group = callback(&format!("pt:{CHAT}"), 2, 1);
    group
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat = serde_json::from_value(json!({"id":CHAT,"type":"supergroup"}))?;
    let effects = e.handle(&group, AT).await?;
    // A group click opens the points panel in the actor's private chat.
    assert_eq!(screen(&effects).method, "sendMessage");
    assert_eq!(screen(&effects).body["chat_id"], 2);
    assert!(screen(&effects).body.get("message_id").is_none());
    assert!(
        !screen(&effects).body["reply_markup"]
            .to_string()
            .contains("start=")
    );
    assert!(effects.iter().all(|x| x.body["chat_id"] != CHAT));
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    e.handle(&input(&format!("/start points_{CHAT}"), 2, 2), AT)
        .await?;
    e.handle(&callback(&format!("ptfind:{CHAT}"), 2, 3), AT)
        .await?;
    let mut hidden = input("123", 2, 4);
    hidden.message.as_mut().unwrap().extra.insert(
        "forward_origin".into(),
        json!({"type":"hidden_user","sender_user_name":"Hidden"}),
    );
    assert!(e.handle(&hidden, AT).await.is_err());
    hidden.message.as_mut().unwrap().extra.insert(
        "forward_origin".into(),
        json!({"type":"user","sender_user":{"id":7}}),
    );
    let effects = e.handle(&hidden, AT).await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("<code>7</code>")
    );
    e.handle(&callback(&format!("ptedit:{CHAT}:7"), 2, 5), AT)
        .await?;
    assert!(e.handle(&input("0", 2, 6), AT).await.is_err());
    let effects = e.handle(&input("+25", 2, 7), AT).await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("+25")
    );
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    assert_eq!(entries(&e).await?, 0);
    e.handle(&callback(&format!("ptedit:{CHAT}:7"), 2, 8), AT)
        .await?;
    api.member(CHAT, 2, "member");
    // The member-change update Telegram sends retires the cached record.
    e.lookups.forget(CHAT, 2);
    assert!(e.handle(&input("50", 2, 9), AT).await.is_err());
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    api.member(CHAT, 2, "creator");
    e.lookups.forget(CHAT, 2);
    e.handle(&callback(&format!("pt:{CHAT}"), 2, 10), AT)
        .await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    Ok(())
}
#[tokio::test]
async fn public_buttons_check_membership_and_daily_checkin_uses_group_timezone_once() -> Result<()>
{
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "points", &points::Settings::default())
        .await?;
    let mut event = callback(&format!("ptcheck:{CHAT}"), 7, 1);
    event
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat = serde_json::from_value(json!({"id":CHAT,"type":"supergroup"}))?;
    assert!(e.handle(&event, AT).await.is_err());
    let settings = points::Settings {
        enabled: true,
        streak_bonus: 1,
        ..Default::default()
    };
    e.db.put_settings(&e.scope(CHAT), "points", &settings)
        .await?;
    let before = chrono::DateTime::parse_from_rfc3339("2026-09-23T15:59:59Z")?.timestamp();
    let (a, b) = tokio::join!(e.handle(&event, before), e.handle(&event, before));
    a?;
    b?;
    assert_eq!(balance(&e).await?, 5);
    let effects = e.handle(&event, before + 1).await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("連續簽到日數：2")
    );
    assert_eq!(balance(&e).await?, 11);
    e.db.put_settings(&e.scope(CHAT), "points", &points::Settings::default())
        .await?;
    assert!(e.handle(&event, before + 86401).await.is_err());
    api.member(CHAT, 7, "left");
    // The member-change update Telegram sends retires the cached record.
    e.lookups.forget(CHAT, 7);
    for key in ["ptself", "ptrank", "ptcheck"] {
        event.callback_query.as_mut().unwrap().data = format!("{key}:{CHAT}");
        assert!(e.handle(&event, AT).await.is_err());
    }
    assert!(
        e.handle(&callback(&format!("ptedit:{CHAT}:7"), 7, 3), AT)
            .await
            .is_err()
    );
    assert_eq!(entries(&e).await?, 0);
    Ok(())
}
#[tokio::test]
async fn with_points_off_nothing_is_adjusted_and_the_groups_buttons_say_so() -> Result<()> {
    // 09-29 R63: 積分 off means no change, and no balance or ranking shown in
    // the group; the managers' private views stay.
    let (e, _) = setup().await?;
    let pending = proposal(&e, 50, 2, 1).await?;
    e.db.put_settings(&e.scope(CHAT), "points", &points::Settings::default())
        .await?;
    let off = |result: Result<Vec<Effect>>| {
        assert_eq!(result.unwrap_err().to_string(), "本群尚未開啟積分功能。");
    };
    // A pending change is not made, nor a new one proposed.
    off(confirm(&e, &pending, 2).await);
    assert!(proposal(&e, 10, 2, 3).await.is_err());
    assert_eq!(balance(&e).await?, 0);
    assert_eq!(entries(&e).await?, 0);
    // Old buttons in the group: a member's balance and the ranking.
    for (id, key) in [(4, "ptself"), (5, "ptrank")] {
        let mut event = callback(&format!("{key}:{CHAT}"), 7, id);
        event
            .callback_query
            .as_mut()
            .unwrap()
            .message
            .as_mut()
            .unwrap()
            .chat = serde_json::from_value(json!({"id":CHAT,"type":"supergroup"}))?;
        off(e.handle(&event, AT).await);
    }
    // The manager still sees the ranking privately; cancelling is no change.
    e.handle(&callback(&format!("ptrank:{CHAT}"), 2, 6), AT)
        .await?;
    e.handle(&callback(&format!("ptcancel:{}", pending.id), 2, 7), AT)
        .await?;
    assert_eq!(
        adjustments::get(&e.db, &e.tenant, &pending.id).await?.state,
        "cancelled"
    );
    // On again: a change goes through.
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &points::Settings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let item = proposal(&e, 50, 2, 8).await?;
    confirm(&e, &item, 9).await?;
    assert_eq!(balance(&e).await?, 50);
    Ok(())
}
#[tokio::test]
async fn adjustment_receipts_survive_reopen_and_group_upgrade_without_reapplying() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite://{}?mode=rwc",
            folder.path().join("points.sqlite").display()
        )
    });
    let (mut e, _) = setup_url(&url).await?;
    let done = proposal(&e, 50, 2, 1).await?;
    confirm(&e, &done, 2).await?;
    let pending = proposal(&e, 20, 2, 3).await?;
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    e.db.migrate().await?;
    assert_eq!(
        adjustments::get(&e.db, &e.tenant, &pending.id).await?,
        pending
    );
    let new = -1009876543210_i64;
    let upgrade: Update = serde_json::from_value(
        json!({"update_id":90,"message":{"message_id":90,"date":AT,"chat":{"id":CHAT,"type":"group"},"migrate_to_chat_id":new}}),
    )?;
    e.handle(&upgrade, AT).await?;
    let moved = adjustments::get(&e.db, &e.tenant, &pending.id).await?;
    assert_eq!(moved.state, "cancelled");
    assert_eq!(moved.scope.chat, new);
    assert!(confirm(&e, &pending, 4).await.is_err());
    confirm(&e, &done, 5).await?;
    assert_eq!(points::balance(&e.db, &e.scope(new), 7).await?, 50);
    assert_eq!(entries(&e).await?, 1);
    assert_eq!(
        migration::normalize_callback(&e.db, &e.tenant, &format!("ptuser:{CHAT}:7")).await?,
        format!("ptuser:{new}:7")
    );
    Ok(())
}
#[tokio::test]
async fn adjustment_history_is_paginated_and_owned_by_its_requesting_administrator() -> Result<()> {
    let (e, _) = setup().await?;
    for id in 1..11 {
        proposal(&e, id, 2, id).await?;
    }
    let page = adjustments::history(&e.db, &e.scope(CHAT), 2, 0).await?;
    assert_eq!(page.len(), 9);
    let effects = e
        .handle(&callback(&format!("pthistory:{CHAT}:0"), 2, 20), AT)
        .await?;
    assert!(
        buttons(screen(&effects))
            .iter()
            .any(|b| b["callback_data"] == format!("pthistory:{CHAT}:1"))
    );
    let effects = e
        .handle(&callback(&format!("pthistory:{CHAT}:1"), 2, 21), AT)
        .await?;
    assert_eq!(
        buttons(screen(&effects))
            .iter()
            .filter(|b| b["callback_data"]
                .as_str()
                .unwrap()
                .starts_with("ptstatus:"))
            .count(),
        2
    );
    assert!(
        adjustments::history(&e.db, &e.scope(CHAT), 3, 0)
            .await?
            .is_empty()
    );
    assert!(
        e.handle(&callback(&format!("ptstatus:{}", page[0].id), 3, 22), AT)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn group_point_input_and_confirmation_continue_privately_and_actor_bound() -> Result<()> {
    let (e, _) = setup().await?;
    let mut begin = callback(&format!("ptedit:{CHAT}:7"), 2, 501);
    begin
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat = serde_json::from_value(json!({"id":CHAT,"type":"supergroup"}))?;
    let effects = e.handle(&begin, AT).await?;
    // The prompt goes to the private chat; the value is typed there.
    assert_eq!(screen(&effects).method, "sendMessage");
    assert_eq!(screen(&effects).body["chat_id"], 2);
    let reply = input("+50", 2, 502);
    let effects = e.handle(&reply, AT).await?;
    assert_eq!(screen(&effects).method, "sendMessage");
    assert_eq!(screen(&effects).body["chat_id"], 2);
    assert_eq!(balance(&e).await?, 0);
    let confirm_data = buttons(screen(&effects))
        .into_iter()
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|v| v.starts_with("ptconfirm:"))
        })
        .unwrap()
        .to_owned();
    // Confirmation is clicked on the private menu and updates it in place.
    let mut confirm = callback(&confirm_data, 3, 503);
    assert!(e.handle(&confirm, AT).await.is_err());
    confirm.callback_query.as_mut().unwrap().from.id = 2;
    confirm
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat = serde_json::from_value(json!({"id":2,"type":"private"}))?;
    for _ in 0..2 {
        let effects = e.handle(&confirm, AT).await?;
        assert_eq!(screen(&effects).body["chat_id"], 2);
        assert_eq!(screen(&effects).body["message_id"], 11);
        assert_eq!(screen(&effects).method, "editMessageText");
    }
    assert_eq!(balance(&e).await?, 50);
    assert_eq!(entries(&e).await?, 1);
    Ok(())
}

#[tokio::test]
async fn point_panels_carry_the_premium_emoji() -> Result<()> {
    // 09-27: the secondary menus (points, cards, members) use the reference
    // bot's animated emoji like the main panel does.
    let (e, _) = setup().await?;
    let home = e.handle(&callback(&format!("pt:{CHAT}"), 2, 1), AT).await?;
    let panel = screen(&home);
    assert!(
        panel.body["text"]
            .as_str()
            .unwrap()
            .starts_with("<tg-emoji"),
        "{}",
        panel.body["text"]
    );
    let icons = |panel: &Effect| -> Vec<String> {
        buttons(panel)
            .iter()
            .filter(|b| b.get("icon_custom_emoji_id").is_some())
            .map(|b| b["callback_data"].as_str().unwrap().to_owned())
            .collect()
    };
    let with_icons = icons(panel);
    for data in [
        format!("ptself:{CHAT}"),
        format!("ptrank:{CHAT}"),
        format!("ptcheck:{CHAT}"),
        format!("m:{CHAT}:points"),
    ] {
        assert!(with_icons.contains(&data), "{data}: {with_icons:?}");
    }
    let rank = e
        .handle(&callback(&format!("ptrank:{CHAT}"), 2, 2), AT)
        .await?;
    let panel = screen(&rank);
    assert!(
        panel.body["text"]
            .as_str()
            .unwrap()
            .starts_with("<tg-emoji")
    );
    assert!(icons(panel).contains(&format!("ptrank:{CHAT}")));
    Ok(())
}
