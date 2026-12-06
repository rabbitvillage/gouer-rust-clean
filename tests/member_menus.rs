use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    content::{migration, welcome},
    db::Database,
    model::{Effect, Update, User},
    moderation::member_actions as actions,
    runtime::execute_job_at,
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
    members: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<(String, Value)>>,
    kind: Mutex<Option<String>>,
    outcome: Mutex<Option<String>>,
}
impl Api {
    fn member(&self, id: i64, status: &str) {
        self.members.lock().unwrap().insert(id,json!({"status":status,"user":{"id":id,"first_name":"<兔&子>"},"is_member":true,"can_restrict_members":true}));
    }
    fn mutations(&self) -> Vec<(String, Value)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| !m.starts_with("get"))
            .cloned()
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
            "getChat" => {
                json!({"id":body["chat_id"],"type":self.kind.lock().unwrap().as_deref().unwrap_or("supergroup"),"title":"群 <A&B>","permissions":{"can_send_messages":true,"can_send_photos":true}})
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":2}}]),
            "getChatMemberCount" => json!(5),
            "getChatMember" => {
                let id = body["user_id"].as_i64().unwrap();
                self.members.lock().unwrap().get(&id).cloned().unwrap_or_else(||json!({"status":if id==2{"creator"}else if matches!(id,3|99){"administrator"}else{"member"},"can_restrict_members":true,"user":{"id":id,"first_name":"<兔&子>"}}))
            }
            "banChatMember" => {
                match self.outcome.lock().unwrap().as_deref() {
                    Some("transport") => return Err(ApiError::Transport),
                    Some("reject") => {
                        return Err(ApiError::Rejected {
                            code: 400,
                            retry_after: None,
                        });
                    }
                    Some("invalid") => return Ok(json!({"unexpected":true})),
                    _ => {}
                }
                self.member(body["user_id"].as_i64().unwrap(), "kicked");
                json!(true)
            }
            "unbanChatMember" => {
                self.member(body["user_id"].as_i64().unwrap(), "left");
                json!(true)
            }
            "restrictChatMember" => json!(true),
            _ => panic!("unexpected platform call {method}"),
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
        panic!("no uploads")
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
    Ok((e, api))
}
fn callback(data: &str, actor: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb-{id}"),"from":{"id":actor,"first_name":"Admin"},"message":{"message_id":11,"date":AT,"chat":{"id":actor,"type":"private"},"from":{"id":99,"is_bot":true},"text":"Old menu"},"data":data}})).unwrap()
}
fn input(text: &str, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":2,"type":"private"},"from":{"id":2,"first_name":"Admin"},"text":text}})).unwrap()
}
fn screen(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .find(|e| e.body.get("reply_markup").is_some())
        .unwrap()
}
fn buttons(e: &Effect) -> Vec<&Value> {
    e.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .collect()
}
async fn proposal(e: &Engine, kind: &str, seconds: i64, id: i64) -> Result<actions::Action> {
    let effects = e
        .handle(
            &callback(&format!("memberdo:{CHAT}:7:{kind}:{seconds}"), 2, id),
            AT,
        )
        .await?;
    let data = buttons(screen(&effects))
        .into_iter()
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|s| s.starts_with("memberconfirm:"))
        })
        .unwrap();
    actions::get(&e.db, &e.tenant, data.split_once(':').unwrap().1).await
}
async fn count_jobs(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE 'member:%'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?)
}
async fn confirm(e: &Engine, item: &actions::Action, id: i64) -> Result<Vec<Effect>> {
    e.handle(
        &callback(&format!("memberconfirm:{}", item.id), 2, id),
        AT + 1,
    )
    .await
}
async fn state(e: &Engine, id: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE tenant=? AND id=?"))
            .bind(&e.tenant)
            .bind(id)
            .fetch_one(&e.db.pool)
            .await?,
    )
}
async fn observed(e: &Engine, chat: i64, id: i64, name: &str, at: i64) -> Result<()> {
    e.db.save_user(
        &e.tenant,
        &User {
            id,
            first_name: name.into(),
            ..Default::default()
        },
    )
    .await?;
    sqlx::query(&e.db.sql("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)"))
        .bind(&e.tenant).bind(chat).bind(id).bind(id).bind(at).execute(&e.db.pool).await?;
    Ok(())
}

#[tokio::test]
async fn recent_member_selection_is_group_scoped_paginated_and_read_only() -> Result<()> {
    let (e, api) = setup().await?;
    for id in 7..17 {
        observed(&e, CHAT, id, &format!("Member {id}"), AT - id).await?;
    }
    observed(&e, -9999, 60, "UNRELATED", AT + 1).await?;
    let visitor = User {
        id: 70,
        first_name: "New arrival".into(),
        ..Default::default()
    };
    welcome::observe(&e.db, &e.scope(CHAT), &visitor, "Group", AT + 2, 70, true).await?;
    let effects = e
        .handle(&callback(&format!("members:{CHAT}:0"), 2, 1), AT)
        .await?;
    let panel = screen(&effects);
    assert_eq!(panel.method, "editMessageText");
    // The list carries the premium emoji (09-27), like the main panel.
    assert!(
        panel.body["text"]
            .as_str()
            .unwrap()
            .starts_with("<tg-emoji")
    );
    assert!(
        buttons(panel)
            .iter()
            .any(|b| b["callback_data"] == format!("ginfo:{CHAT}")
                && b.get("icon_custom_emoji_id").is_some())
    );
    assert!(
        panel.body["text"]
            .as_str()
            .unwrap()
            .contains("群 &lt;A&amp;B&gt;")
    );
    assert!(panel.body.to_string().contains("New arrival"));
    assert!(!panel.body.to_string().contains("UNRELATED"));
    assert!(
        buttons(panel)
            .iter()
            .any(|b| b["callback_data"] == format!("members:{CHAT}:1"))
    );
    for b in buttons(panel) {
        assert!(b["callback_data"].as_str().unwrap().len() <= 64);
    }
    let effects = e
        .handle(&callback(&format!("members:{CHAT}:1"), 2, 2), AT)
        .await?;
    assert!(!screen(&effects).body.to_string().contains("New arrival"));
    let effects = e
        .handle(&callback(&format!("member:{CHAT}:7"), 2, 3), AT)
        .await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("&lt;兔&amp;子&gt;")
    );
    assert_eq!(count_jobs(&e).await?, 0);
    assert!(api.mutations().is_empty());
    for lang in ["zh-TW", "zh-CN", "en"] {
        e.db.set_preferences(&e.tenant, 2, lang, "Asia/Taipei")
            .await?;
        for id in [2, 3, 99] {
            let effects = e
                .handle(&callback(&format!("member:{CHAT}:{id}"), 2, 4), AT)
                .await?;
            assert!(!screen(&effects).body.to_string().contains('…'));
            assert!(!buttons(screen(&effects)).iter().any(|b| {
                b["callback_data"]
                    .as_str()
                    .unwrap()
                    .starts_with("memberdo:")
            }));
        }
    }
    Ok(())
}
#[tokio::test]
async fn confirmation_is_durable_actor_bound_and_enqueues_once_even_concurrently() -> Result<()> {
    let (e, api) = setup().await?;
    let item = proposal(&e, "mute", 300, 1).await?;
    assert_eq!(item.state, "pending");
    assert_eq!(count_jobs(&e).await?, 0);
    assert!(
        e.handle(
            &callback(&format!("memberconfirm:{}", item.id), 3, 2),
            AT + 1
        )
        .await
        .is_err()
    );
    let (a, b) = tokio::join!(confirm(&e, &item, 3), confirm(&e, &item, 4));
    a?;
    b?;
    assert_eq!(count_jobs(&e).await?, 1);
    let audit: i64 =
        sqlx::query_scalar(&e.db.sql(
            "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='member_action_confirmed'",
        ))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(audit, 1);
    let job = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
    execute_job_at(&e, &job, AT + 1).await?;
    assert_eq!(state(&e, &job.id).await?, "done");
    assert_eq!(api.mutations().len(), 1);
    assert_eq!(api.mutations()[0].1["until_date"], AT + 301);
    assert!(api.mutations()[0].1.get("_manual_moderation").is_none());
    confirm(&e, &item, 5).await?;
    assert_eq!(count_jobs(&e).await?, 1);
    let effects = e
        .handle(
            &callback(&format!("memberstatus:{}", item.id), 2, 6),
            AT + 2,
        )
        .await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("已成功")
    );
    Ok(())
}
#[tokio::test]
async fn cancellation_expiry_and_scope_changes_do_not_queue_actions() -> Result<()> {
    for case in 0..5 {
        let (mut e, api) = setup().await?;
        let item = proposal(&e, "ban", 0, 1).await?;
        if case == 0 {
            e.handle(
                &callback(&format!("membercancel:{}", item.id), 2, 2),
                AT + 1,
            )
            .await?;
            assert!(confirm(&e, &item, 3).await.is_err());
        } else if case == 1 {
            assert!(
                e.handle(
                    &callback(&format!("memberconfirm:{}", item.id), 2, 2),
                    AT + 300
                )
                .await
                .is_err()
            );
        } else if case == 2 {
            e.access = Access::restricted([-9999], [2])?;
            assert!(confirm(&e, &item, 2).await.is_err());
        } else if case == 3 {
            api.member(2, "member");
            assert!(confirm(&e, &item, 2).await.is_err());
        } else {
            e.tenant = uuid::Uuid::new_v4().simple().to_string();
            assert!(confirm(&e, &item, 2).await.is_err());
        }
        assert_eq!(count_jobs(&e).await?, 0);
        assert!(api.mutations().is_empty());
    }
    Ok(())
}
#[tokio::test]
async fn execution_rechecks_rights_target_and_exact_confirmed_payload() -> Result<()> {
    for case in 0..7 {
        let (e, api) = setup().await?;
        let item = proposal(&e, "mute", 300, 1).await?;
        confirm(&e, &item, 2).await?;
        let mut job = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
        match case {
            0 => api.member(2, "member"),
            1 => api.member(99, "member"),
            2 => api.member(7, "administrator"),
            3 => api.member(7, "left"),
            4 => job.body["body"]["user_id"] = json!(8),
            5 => job.body["body"]["until_date"] = json!(AT + 999999),
            _ => {}
        }
        execute_job_at(&e, &job, if case == 6 { AT + 302 } else { AT + 2 }).await?;
        assert_eq!(state(&e, &job.id).await?, "cancelled", "case {case}");
        assert!(api.mutations().is_empty(), "case {case}");
    }
    Ok(())
}
#[tokio::test]
async fn kick_release_requires_confirmed_receipt_and_survives_actor_revocation() -> Result<()> {
    let (e, api) = setup().await?;
    let item = proposal(&e, "kick", 0, 1).await?;
    confirm(&e, &item, 2).await?;
    let ban = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
    assert!(e.db.claim_job(&e.tenant, AT + 1).await?.is_none());
    execute_job_at(&e, &ban, AT + 1).await?;
    api.member(2, "member");
    let release = e.db.claim_job(&e.tenant, AT + 2).await?.unwrap();
    execute_job_at(&e, &release, AT + 2).await?;
    assert_eq!(state(&e, &release.id).await?, "done");
    let calls = api.mutations();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1["until_date"], AT + 61);
    assert_eq!(calls[1].1["only_if_banned"], true);
    Ok(())
}
#[tokio::test]
async fn uncertain_or_invalid_ban_receipts_never_release_or_retry_automatically() -> Result<()> {
    for outcome in ["transport", "invalid", "reject"] {
        let (e, api) = setup().await?;
        let item = proposal(&e, "kick", 0, 1).await?;
        confirm(&e, &item, 2).await?;
        *api.outcome.lock().unwrap() = Some(outcome.into());
        let ban = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
        execute_job_at(&e, &ban, AT + 1).await?;
        assert_eq!(
            state(&e, &ban.id).await?,
            if outcome == "reject" {
                "failed"
            } else {
                "uncertain"
            }
        );
        // Receipt finalizers may still be pending; no platform mutation may be reclaimed.
        for _ in 0..3 {
            let Some(finish) = e.db.claim_job(&e.tenant, AT + 1000).await? else {
                break;
            };
            assert_eq!(finish.kind, "delivery_finish");
            execute_job_at(&e, &finish, AT + 1000).await?;
        }
        assert!(e.db.claim_job(&e.tenant, AT + 1000).await?.is_none());
        confirm(&e, &item, 3).await?;
        assert_eq!(count_jobs(&e).await?, 2);
        assert_eq!(api.mutations().len(), 1);
        let effects = e
            .handle(
                &callback(&format!("memberstatus:{}", item.id), 2, 4),
                AT + 1000,
            )
            .await?;
        assert!(
            screen(&effects).body["text"]
                .as_str()
                .unwrap()
                .contains(if outcome == "reject" {
                    "失敗"
                } else {
                    "結果未明"
                })
        );
    }
    Ok(())
}
#[tokio::test]
async fn member_search_and_custom_duration_stay_in_context_cancelable_and_rechecked() -> Result<()>
{
    let (e, api) = setup().await?;
    let mut group = callback(&format!("members:{CHAT}:0"), 2, 1);
    group
        .callback_query
        .as_mut()
        .unwrap()
        .message
        .as_mut()
        .unwrap()
        .chat = serde_json::from_value(json!({"id":CHAT,"type":"supergroup"}))?;
    let effects = e.handle(&group, AT).await?;
    // A group click opens the member panel in the actor's private chat.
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
    e.handle(&input(&format!("/start members_{CHAT}"), 2), AT)
        .await?;
    e.handle(&callback(&format!("memberfind:{CHAT}"), 2, 3), AT)
        .await?;
    assert!(e.handle(&input("@hidden", 4), AT).await.is_err());
    let mut hidden = input("123", 5);
    hidden.message.as_mut().unwrap().extra.insert(
        "forward_origin".into(),
        json!({"type":"hidden_user","sender_user_name":"Hidden"}),
    );
    assert!(e.handle(&hidden, AT).await.is_err());
    let mut forwarded = input("123", 6);
    forwarded.message.as_mut().unwrap().extra.insert(
        "forward_origin".into(),
        json!({"type":"user","sender_user":{"id":7,"first_name":"Member"}}),
    );
    let effects = e.handle(&forwarded, AT).await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("<code>7</code>")
    );
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    e.handle(
        &callback(&format!("membertime:{CHAT}:7:mute:custom"), 2, 6),
        AT,
    )
    .await?;
    assert!(e.handle(&input("0m", 7), AT).await.is_err());
    let effects = e.handle(&input("2h", 8), AT).await?;
    assert!(
        screen(&effects).body["text"]
            .as_str()
            .unwrap()
            .contains("2 小時")
    );
    assert_eq!(count_jobs(&e).await?, 0);
    e.handle(&callback(&format!("memberfind:{CHAT}"), 2, 9), AT)
        .await?;
    api.member(2, "member");
    // The member-change update Telegram sends retires the cached record.
    e.lookups.forget(CHAT, 2);
    assert!(e.handle(&input("7", 10), AT).await.is_err());
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    api.member(2, "creator");
    e.lookups.forget(CHAT, 2);
    e.handle(&callback(&format!("members:{CHAT}:0"), 2, 11), AT)
        .await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    assert!(api.mutations().is_empty());
    Ok(())
}
#[tokio::test]
async fn member_state_group_kind_and_durations_limit_available_actions() -> Result<()> {
    let (e, api) = setup().await?;
    assert!(
        actions::propose(&e, CHAT, 2, 7, "mute", 0, "x", AT)
            .await
            .is_err()
    );
    assert!(
        actions::propose(&e, CHAT, 2, 7, "ban", 366 * 86400, "x", AT)
            .await
            .is_err()
    );
    assert!(
        actions::propose(&e, CHAT, 2, 7, "unban", 0, "x", AT)
            .await
            .is_err()
    );
    api.member(7, "kicked");
    // The member-change update Telegram sends retires the cached record.
    e.lookups.forget(CHAT, 7);
    let effects = e
        .handle(&callback(&format!("member:{CHAT}:7"), 2, 1), AT)
        .await?;
    let actions: Vec<_> = buttons(screen(&effects))
        .into_iter()
        .filter_map(|b| b["callback_data"].as_str())
        .filter(|d| d.starts_with("memberdo:"))
        .collect();
    assert_eq!(actions, vec![format!("memberdo:{CHAT}:7:unban:0")]);
    let item = proposal(&e, "unban", 0, 2).await?;
    confirm(&e, &item, 3).await?;
    let job = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
    execute_job_at(&e, &job, AT + 1).await?;
    api.member(7, "restricted");
    e.lookups.forget(CHAT, 7);
    let item = proposal(&e, "unmute", 0, 4).await?;
    confirm(&e, &item, 5).await?;
    let job = e.db.claim_job(&e.tenant, AT + 1).await?.unwrap();
    execute_job_at(&e, &job, AT + 1).await?;
    assert!(api.mutations().last().unwrap().1["permissions"]["can_send_messages"] == true);
    *api.kind.lock().unwrap() = Some("group".into());
    e.lookups.forget_chat(CHAT);
    assert!(
        actions::propose(&e, CHAT, 2, 7, "mute", 300, "group", AT)
            .await
            .is_err()
    );
    assert!(
        actions::propose(&e, CHAT, 2, 7, "ban", 300, "group", AT)
            .await
            .is_err()
    );
    actions::propose(&e, CHAT, 2, 7, "ban", 0, "group", AT).await?;
    *api.kind.lock().unwrap() = Some("channel".into());
    e.lookups.forget_chat(CHAT);
    assert!(
        e.handle(&callback(&format!("members:{CHAT}:0"), 2, 6), AT)
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn history_is_actor_scoped_and_pending_confirmations_survive_database_reopen() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite://{}?mode=rwc",
            folder.path().join("members.sqlite").display()
        )
    });
    let (mut e, _) = setup_url(&url).await?;
    let item = proposal(&e, "ban", 0, 1).await?;
    let tenant = e.tenant.clone();
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    e.db.migrate().await?;
    let restored = actions::get(&e.db, &tenant, &item.id).await?;
    assert_eq!(restored, item);
    let effects = e
        .handle(&callback(&format!("memberhistory:{CHAT}:0"), 2, 2), AT)
        .await?;
    assert!(screen(&effects).body.to_string().contains(&item.id));
    let effects = e
        .handle(&callback(&format!("memberhistory:{CHAT}:0"), 3, 3), AT)
        .await?;
    assert!(!screen(&effects).body.to_string().contains(&item.id));
    confirm(&e, &item, 4).await?;
    assert_eq!(count_jobs(&e).await?, 1);
    Ok(())
}
#[tokio::test]
async fn group_upgrade_cancels_pending_confirmation_and_moves_history() -> Result<()> {
    let (e, _) = setup().await?;
    let item = proposal(&e, "ban", 0, 1).await?;
    let new = -1009876543210_i64;
    let update: Update = serde_json::from_value(
        json!({"update_id":80,"message":{"message_id":80,"date":AT,"chat":{"id":CHAT,"type":"group"},"migrate_to_chat_id":new}}),
    )?;
    e.handle(&update, AT).await?;
    let moved = actions::get(&e.db, &e.tenant, &item.id).await?;
    assert_eq!(moved.scope.chat, new);
    assert_eq!(moved.state, "cancelled");
    assert!(confirm(&e, &item, 2).await.is_err());
    assert_eq!(count_jobs(&e).await?, 0);
    assert_eq!(
        migration::normalize_callback(&e.db, &e.tenant, &format!("member:{CHAT}:7")).await?,
        format!("member:{new}:7")
    );
    Ok(())
}

#[tokio::test]
async fn group_member_duration_and_confirmation_continue_privately_and_actor_bound() -> Result<()> {
    let (e, _) = setup().await?;
    let mut begin = callback(&format!("membertime:{CHAT}:7:mute:custom"), 2, 501);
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
    let reply = input("5m", 502);
    let effects = e.handle(&reply, AT).await?;
    assert_eq!(screen(&effects).method, "sendMessage");
    assert_eq!(screen(&effects).body["chat_id"], 2);
    let data = screen(&effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .find_map(|b| {
            b["callback_data"]
                .as_str()
                .filter(|v| v.starts_with("memberconfirm:"))
        })
        .unwrap()
        .to_owned();
    // Confirmation is clicked on the private menu and updates it in place.
    let mut confirm = callback(&data, 3, 503);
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
    let count: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND kind='telegram'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(count, 1);
    Ok(())
}
