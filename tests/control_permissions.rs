use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        operators, settings,
        standing::Standing,
    },
    content::{delivery, group, library},
    db::Database,
    engagement::points,
    model::{Effect, Update},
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
    permissions: Mutex<Option<Value>>,
    ban_result: Mutex<Option<Value>>,
    unavailable: Mutex<bool>,
}
impl Api {
    fn member(&self, id: i64, value: Value) {
        self.members.lock().unwrap().insert(id, value);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, v)| v.clone())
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
        if *self.unavailable.lock().unwrap() && method == "getChatMember" {
            return Err(ApiError::Transport);
        }
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                self.members.lock().unwrap().get(&user).cloned().unwrap_or_else(||match user {
                    1 => json!({"status":"creator"}),
                    2|99 => json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"can_pin_messages":true,"can_invite_users":true}),
                    _ => json!({"status":"member"}),
                })
            }
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":"Test group","permissions":self.permissions.lock().unwrap().clone().unwrap_or(json!({"can_send_messages":true,"can_send_photos":true}))})
            }
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":1}}]),
            "sendMessage" => json!({"message_id":50,"date":AT}),
            "banChatMember" => self
                .ban_result
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(json!(true)),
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
async fn setup_url(url: &str) -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let db = Database::connect(url).await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    Ok((
        Engine {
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
        },
        api,
    ))
}
/// User 1 is the group's creator; the administrator 2 is on its 授權名單
/// (1.1), as the owner would list who manages with the bot.
async fn setup() -> Result<(Engine, Arc<Api>)> {
    let (e, api) =
        setup_url(&std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()))
            .await?;
    operators::add(&e.db, &e.tenant, 2, 1, AT).await?;
    Ok((e, api))
}

#[tokio::test]
async fn command_input_errors_are_delivered_once_in_three_languages_without_actions() -> Result<()>
{
    for (language, points_hint, target_hint, id_hint, duration_hint, extra_hint) in [
        (
            "zh-TW",
            "積分增減請輸入整數",
            "缺少操作對象",
            "使用者編號須為正整數",
            "時間須介於",
            "指令參數過多",
        ),
        (
            "zh-CN",
            "积分增减请输入整数",
            "缺少操作对象",
            "用户编号须为正整数",
            "时间须介于",
            "指令参数过多",
        ),
        (
            "en",
            "Enter a whole number",
            "No target was specified",
            "The user ID must be",
            "Duration must be",
            "Too many arguments",
        ),
    ] {
        let (e, api) = setup().await?;
        let initial = message("/points", 2, CHAT, 99);
        e.db.save_user(
            &e.tenant,
            initial.message.as_ref().unwrap().from.as_ref().unwrap(),
        )
        .await?;
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        // The amount's hints are for a group with 積分 on (09-29 R63: off,
        // /points only says so).
        e.db.put_settings(&e.scope(CHAT), "points", &json!({"enabled":true}))
            .await?;
        for (index, (command, hint)) in [
            ("/points abc", points_hint),
            ("/points 1.5", points_hint),
            ("/points 9999999999999999999999999", points_hint),
            ("/points -1000000001", points_hint),
            ("/points 5 extra", extra_hint),
            ("/mute", target_hint),
            ("/unmute", target_hint),
            ("/ban", target_hint),
            ("/unban", target_hint),
            ("/kick", target_hint),
            ("/mute abc", id_hint),
            ("/ban -5", id_hint),
            ("/mute 10 0", duration_hint),
            ("/ban 10 9999999999999999999w", duration_hint),
            ("/ban 10 1h extra", extra_hint),
        ]
        .into_iter()
        .enumerate()
        {
            let update = message(command, 2, CHAT, index as i64 + 1);
            e.db.receive(&e.tenant, &update).await?;
            e.process(&update, AT).await?;
            // Reprocessing the same update must not enqueue a second warning.
            e.process(&update, AT).await?;
            let (state, attempts): (String, i64) = sqlx::query_as(
                &e.db
                    .sql("SELECT state,attempts FROM inbox WHERE tenant=? AND update_id=?"),
            )
            .bind(&e.tenant)
            .bind(update.update_id)
            .fetch_one(&e.db.pool)
            .await?;
            assert_eq!((state.as_str(), attempts), ("done", 0));
            drain(&e, AT).await?;
            let replies = api.calls("sendMessage");
            assert_eq!(replies.len(), index + 1, "{language}: {command}");
            let reply = replies.last().unwrap();
            assert_eq!(reply["chat_id"], CHAT);
            assert!(reply["text"].as_str().unwrap().contains(hint), "{reply}");
        }
        assert_eq!(points::balance(&e.db, &e.scope(CHAT), 2).await?, 0);
        for query in [
            "SELECT COUNT(*) FROM point_entries WHERE tenant=?",
            "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='moderation_command'",
        ] {
            let count: i64 = sqlx::query_scalar(&e.db.sql(query))
                .bind(&e.tenant)
                .fetch_one(&e.db.pool)
                .await?;
            assert_eq!(count, 0);
        }
        assert!(api.calls("banChatMember").is_empty());
        assert!(api.calls("unbanChatMember").is_empty());
        assert!(api.calls("restrictChatMember").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn bind_failures_explain_current_actor_bot_and_owner_policy_in_the_origin_chat() -> Result<()>
{
    for (language, actor_hint, bot_hint, group_hint) in [
        (
            "zh-TW",
            "只有群主、業主和業主授權的人可以綁定",
            "機器人設為",
            "群組內傳送",
        ),
        (
            "zh-CN",
            "只有群主、业主和业主授权的人可以绑定",
            "机器人设为",
            "群组内发送",
        ),
        (
            "en",
            "Only the group's owner, the bot's owners and the people they authorized can bind it",
            "Make the bot",
            "Send /bind in the group",
        ),
    ] {
        for case in 0..5 {
            let (mut e, api) = setup().await?;
            e.access = Access::managed();
            let chat = if case == 4 { 2 } else { CHAT };
            let update = message("/bind@test_bot", 2, chat, 1);
            e.db.save_user(
                &e.tenant,
                update.message.as_ref().unwrap().from.as_ref().unwrap(),
            )
            .await?;
            e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
                .await?;
            let hint = match case {
                // An ordinary member the owner did not list.
                0 => {
                    api.member(2, json!({"status":"member"}));
                    revoke(&e, 2).await?;
                    actor_hint
                }
                // Listed, in a group no owner created, and not its
                // administrator (第四組 needs the group's own consent).
                1 => {
                    api.member(1, json!({"status":"administrator"}));
                    api.member(2, json!({"status":"member"}));
                    actor_hint
                }
                2 => {
                    api.member(99, json!({"status":"member"}));
                    bot_hint
                }
                3 => {
                    revoke(&e, 2).await?;
                    actor_hint
                }
                _ => group_hint,
            };
            e.db.receive(&e.tenant, &update).await?;
            e.process(&update, AT).await?;
            e.process(&update, AT).await?;
            drain(&e, AT).await?;
            let replies = api.calls("sendMessage");
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0]["chat_id"], chat);
            assert!(
                replies[0]["text"].as_str().unwrap().contains(hint),
                "{replies:?}"
            );
            let bindings: i64 =
                sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM chats WHERE tenant=?"))
                    .bind(&e.tenant)
                    .fetch_one(&e.db.pool)
                    .await?;
            assert_eq!(bindings, 0);
            assert!(api.calls("banChatMember").is_empty());
            assert!(api.calls("restrictChatMember").is_empty());
        }
    }
    let (mut e, api) = setup().await?;
    e.access = Access::managed();
    *api.unavailable.lock().unwrap() = true;
    assert!(e.process(&message("/bind", 2, CHAT, 1), AT).await.is_err());
    let jobs: i64 = sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=?"))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(jobs, 0);
    Ok(())
}

#[tokio::test]
async fn command_feedback_preserves_scope_authority_and_internal_error_boundaries() -> Result<()> {
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([CHAT], [2])?;
    for (index, command) in ["/points abc@other", "/mute"].into_iter().enumerate() {
        e.process(&message(command, 2, -9999, index as i64 + 1), AT)
            .await?;
    }
    e.process(&message("/mute@another_bot", 2, CHAT, 3), AT)
        .await?;
    assert!(
        e.process(&message("/points abc", 10, CHAT, 4), AT)
            .await
            .is_err()
    );
    // 10-01: a management command from someone who may not operate the bot
    // is answered in the group, briefly.
    let effects = e.handle(&message("/mute", 10, CHAT, 5), AT).await?;
    assert!(
        said(&effects).contains("你沒有權限使用這個指令"),
        "{effects:?}"
    );
    *api.unavailable.lock().unwrap() = true;
    assert!(e.process(&message("/mute", 2, CHAT, 6), AT).await.is_err());
    let jobs: i64 = sqlx::query_scalar(&e.db.sql("SELECT COUNT(*) FROM jobs WHERE tenant=?"))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(jobs, 0);
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn info_uses_localized_roles_and_preserves_self_or_reply_target() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.save_user(
        &e.tenant,
        message("/info", 2, CHAT, 1)
            .message
            .as_ref()
            .unwrap()
            .from
            .as_ref()
            .unwrap(),
    )
    .await?;
    for (language, name_label, role_label, labels) in [
        (
            "zh-TW",
            "名稱",
            "目前身分",
            [
                "群主",
                "管理員",
                "普通成員",
                "受限制成員",
                "已離群",
                "已封禁",
                "無法確認",
            ],
        ),
        (
            "zh-CN",
            "名称",
            "目前身份",
            [
                "群主",
                "管理员",
                "普通成员",
                "受限制成员",
                "已离群",
                "已封禁",
                "无法确认",
            ],
        ),
        (
            "en",
            "Name",
            "Current status",
            [
                "Owner",
                "Administrator",
                "Member",
                "Restricted",
                "Left",
                "Banned",
                "Unknown",
            ],
        ),
    ] {
        e.db.set_preferences(&e.tenant, 2, language, "Asia/Taipei")
            .await?;
        api.member(2, json!({"status":"creator"}));
        let own = e.handle(&message("/info", 2, CHAT, 1), AT).await?;
        assert!(
            own[0].body["text"]
                .as_str()
                .unwrap()
                .contains(&format!("{role_label}：{}", labels[0]))
        );
        assert_eq!(api.calls("getChatMember").last().unwrap()["user_id"], 2);
        for (status, label) in [
            "creator",
            "administrator",
            "member",
            "restricted",
            "left",
            "kicked",
            "future_internal_role",
        ]
        .into_iter()
        .zip(labels)
        {
            api.member(10, json!({"status":status}));
            let mut reply = serde_json::to_value(message("/info", 2, CHAT, 2))?;
            reply["message"]["reply_to_message"] = json!({"message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":10,"first_name":"Target","last_name":"Member"},"text":"hello"});
            let effects = e.handle(&serde_json::from_value(reply)?, AT).await?;
            // The reply, then the handled command's removal (single screen, D6).
            assert_eq!(effects.len(), 2);
            assert_eq!(effects[1].method, "deleteMessage");
            let text = effects[0].body["text"].as_str().unwrap();
            assert!(text.contains(&format!("{name_label}：Target Member")));
            assert!(text.contains(&format!("{role_label}：{label}")), "{text}");
            assert!(!text.contains("future_internal_role"));
            assert_eq!(api.calls("getChatMember").last().unwrap()["user_id"], 10);
        }
    }
    Ok(())
}
fn callback(data: &str, actor: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb-{id}"),"from":{"id":actor,"first_name":"Admin"},"message":{"message_id":1,"date":AT,"chat":{"id":actor,"type":"private"}},"data":data}})).unwrap()
}
fn message(text: &str, actor: i64, chat: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"from":{"id":actor,"first_name":"Admin"},"chat":{"id":chat,"type":if chat<0 {"supergroup"}else{"private"}},"text":text}})).unwrap()
}
/// The owner takes `user` off 授權名單.
async fn revoke(e: &Engine, user: i64) -> Result<()> {
    operators::remove(&e.db, &e.tenant, user).await?;
    Ok(())
}
async fn enqueue(e: &Engine, effects: &[Effect]) -> Result<()> {
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &format!("{}:manual:{}", e.tenant, uuid::Uuid::new_v4()),
        &e.tenant,
        effects,
        AT,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
async fn drain(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..30 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("job queue did not drain")
}
async fn state(e: &Engine, id: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
            .bind(id)
            .fetch_one(&e.db.pool)
            .await?,
    )
}

#[tokio::test]
async fn only_the_owners_and_the_people_they_listed_operate_the_bot() -> Result<()> {
    // 人群權限分組 (10-10): the bot's owner (1, who created the group) and
    // whoever the owners listed; an administrator not listed may not.
    let (e, api) = setup().await?;
    assert!(e.require_manage(CHAT, 1).await.is_ok());
    assert!(e.require_manage(CHAT, 2).await.is_ok());
    assert!(e.require_manage(CHAT, 3).await.is_err());
    // An ordinary member, listed, needs no right of their own in a group an
    // owner created.
    operators::add(&e.db, &e.tenant, 3, 1, AT).await?;
    assert!(e.require_manage(CHAT, 3).await.is_ok());
    // Taken off the list, an administrator may not.
    revoke(&e, 2).await?;
    assert!(e.require_manage(CHAT, 2).await.is_err());
    let unlisted = e.require_manage(CHAT, 2).await.unwrap_err().to_string();
    assert_eq!(unlisted, "只有業主和業主授權的人可以操作機器人。");
    // Someone listed need not be in an owner's group: the panel reaches it
    // from the private chat.
    api.member(3, json!({"status":"left"}));
    assert!(e.require_manage(CHAT, 3).await.is_ok());
    // The list is the bot's, one for all its groups; each tenant has its own.
    assert!(e.require_manage(CHAT - 1, 3).await.is_ok());
    operators::add(&e.db, &e.tenant, 4, 1, AT).await?;
    let stands = async |tenant: &str| {
        gouer::bot::standing::standing(&e.db, e.api.as_ref(), None, tenant, CHAT, 4).await
    };
    assert!(stands(&format!("other-{}", e.tenant)).await?.is_none());
    assert_eq!(stands(&e.tenant).await?, Some(Standing::Manager));
    // Who created a group is whoever the platform says now. Once it is not
    // an owner's, the owner still operates the bot there, its new creator
    // does too, a step below (11-11; nobody to the bot before), and
    // someone listed needs to be its administrator (第四組): the group's
    // own consent.
    api.member(
        1,
        json!({"status":"administrator","can_promote_members":true,"can_restrict_members":true}),
    );
    api.member(5, json!({"status":"creator"}));
    assert!(e.require_manage(CHAT, 1).await.is_ok());
    assert!(e.require_manage(CHAT, 5).await.is_ok());
    assert_eq!(
        gouer::bot::standing::standing(&e.db, e.api.as_ref(), None, &e.tenant, CHAT, 5).await?,
        Some(Standing::Manager)
    );
    assert!(e.require_manage(CHAT, 3).await.is_err());
    assert!(e.require_manage(CHAT, 4).await.is_err());
    api.member(4, json!({"status":"administrator"}));
    assert!(e.require_manage(CHAT, 4).await.is_ok());
    // …and listed, its creator stands there as before.
    operators::add(&e.db, &e.tenant, 5, 1, AT).await?;
    assert!(e.require_manage(CHAT, 5).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn only_the_owners_change_the_list_and_old_policy_buttons_open_it() -> Result<()> {
    let (e, api) = setup().await?;
    // 控制權限's entry and its old toggles open the page that gathers the
    // group's lists (10-08), for whoever may operate the bot; nobody else.
    // 授權名單 is a button away, and leads back there.
    assert!(
        e.handle(&callback(&format!("perm:{CHAT}"), 3, 1), AT)
            .await
            .is_err()
    );
    for (id, data) in [
        (2, format!("perm:{CHAT}")),
        (3, format!("perm:{CHAT}:0:all")),
    ] {
        let page = e.handle(&callback(&data, 2, id), AT).await?;
        let text = page[0].body["text"].as_str().unwrap_or_default();
        assert!(text.contains("控制權限"), "{text}");
        assert!(text.contains("授權名單</b>（1 人）"), "{text}");
        assert!(
            page[0].body["reply_markup"]
                .to_string()
                .contains(&format!("\"ops:{CHAT}\"")),
            "{page:?}"
        );
    }
    let page = e
        .handle(&callback(&format!("ops:{CHAT}"), 2, 10), AT)
        .await?;
    let text = page[0].body["text"].as_str().unwrap_or_default();
    assert!(text.contains("授權名單"), "{text}");
    assert!(text.contains("<code>2</code>"), "{text}");
    assert!(
        page[0].body["reply_markup"]
            .to_string()
            .contains(&format!("\"perm:{CHAT}\"")),
        "{page:?}"
    );
    // 群組命令 carries it too (the owner asked for it there).
    let commands = e.handle(&callback(&format!("gc:{CHAT}"), 2, 9), AT).await?;
    assert!(
        commands[0].body["reply_markup"]
            .to_string()
            .contains(&format!("\"ops:{CHAT}\"")),
        "{commands:?}"
    );
    // Only the bot's owners edit it (10-10; the group's creator before):
    // someone listed reads it.
    assert!(text.contains("只有業主可以修改這份名單"), "{text}");
    assert!(
        e.handle(&callback(&format!("ops:{CHAT}:set"), 2, 4), AT)
            .await
            .is_err()
    );
    e.handle(&callback(&format!("ops:{CHAT}:set"), 1, 5), AT)
        .await?;
    let page = e
        .handle(&message("7\n-2\n@nobody_here", 1, 1, 6), AT)
        .await?;
    let text = page[0].body["text"].as_str().unwrap_or_default();
    assert!(text.contains("已加入 1 人、移出 1 人"), "{text}");
    assert!(text.contains("@nobody_here"), "{text}");
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [7]);
    assert!(e.require_manage(CHAT, 2).await.is_err());
    assert!(e.require_manage(CHAT, 7).await.is_ok());
    let logs: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='operators_changed'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(logs, 1);
    e.handle(&callback(&format!("ops:{CHAT}:rm:7"), 1, 7), AT)
        .await?;
    assert!(operators::list(&e.db, &e.tenant).await?.is_empty());
    // With nobody listed, the owner alone.
    assert!(e.require_manage(CHAT, 7).await.is_err());
    assert!(e.require_manage(CHAT, 1).await.is_ok());
    // The list is the owner's whatever the platform makes of them in this
    // group: it is the bot's, not the group's.
    api.member(1, json!({"status":"member"}));
    e.handle(&callback(&format!("ops:{CHAT}:set"), 1, 8), AT)
        .await?;
    Ok(())
}

fn replying(text: &str, actor: i64, to: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "from":{"id":actor,"first_name":"Admin"},"chat":{"id":CHAT,"type":"supergroup"},"text":text,
        "reply_to_message":{"message_id":id - 1,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":to,"is_bot":false,"first_name":"Member"},"text":"hi"}}}))
    .unwrap()
}
fn said(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|e| e.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn the_owner_lists_and_unlists_people_from_the_group() -> Result<()> {
    let (e, _) = setup().await?;
    // Replying to the member: onto the bot's list, and told what is left to
    // do by hand (the rules spare administrators only).
    let added = e.handle(&replying("/addadmin", 1, 6, 11), AT).await?;
    assert!(said(&added).contains("加入授權名單"), "{}", said(&added));
    assert!(
        said(&added).contains("他在本群還不是管理員"),
        "{}",
        said(&added)
    );
    assert_eq!(
        added[0].body["_after_send"]["delete_after"], 15,
        "{added:?}"
    );
    assert!(operators::listed(&e.db, &e.tenant, 6).await?);
    // Again: already listed, nothing changes.
    let again = e.handle(&replying("/addadmin", 1, 6, 13), AT).await?;
    assert!(
        said(&again).contains("已經在授權名單裡"),
        "{}",
        said(&again)
    );
    // By number, and taken off again.
    e.handle(&message("/addadmin 8", 1, CHAT, 15), AT).await?;
    assert!(operators::listed(&e.db, &e.tenant, 8).await?);
    let removed = e.handle(&message("/deladmin 8", 1, CHAT, 16), AT).await?;
    assert!(
        said(&removed).contains("移出授權名單"),
        "{}",
        said(&removed)
    );
    assert!(!operators::listed(&e.db, &e.tenant, 8).await?);
    // An @username the bot never saw, the bot itself, the creator.
    let unknown = e
        .handle(
            &serde_json::from_value(json!({"update_id":17,"message":{"message_id":17,"date":AT,
                "from":{"id":1,"first_name":"Owner"},"chat":{"id":CHAT,"type":"supergroup"},
                "text":"/addadmin @nobody_here","entities":[{"type":"bot_command","offset":0,"length":9},{"type":"mention","offset":10,"length":12}]}}))?,
            AT,
        )
        .await?;
    assert!(
        said(&unknown).contains("找不到 @nobody_here"),
        "{}",
        said(&unknown)
    );
    let bot = e.handle(&message("/addadmin 99", 1, CHAT, 18), AT).await?;
    assert!(said(&bot).contains("機器人"), "{}", said(&bot));
    let own = e.handle(&replying("/addadmin", 1, 1, 20), AT).await?;
    assert!(said(&own).contains("業主本來就可以"), "{}", said(&own));
    // Anyone but an owner: someone who could act here is told; a member is
    // refused as for any management command.
    let listed = e.handle(&replying("/addadmin", 2, 9, 22), AT).await?;
    assert!(
        said(&listed).contains("只有業主可以增刪授權名單"),
        "{}",
        said(&listed)
    );
    let member = e.handle(&replying("/addadmin", 9, 9, 24), AT).await?;
    assert!(
        said(&member).contains("你沒有權限使用這個指令"),
        "{}",
        said(&member)
    );
    assert!(!operators::listed(&e.db, &e.tenant, 9).await?);
    Ok(())
}

#[tokio::test]
async fn old_buttons_sessions_drafts_points_and_reaction_cannot_bypass_owner_policy() -> Result<()>
{
    let (e, _) = setup().await?;
    let record = library::create(&e.db, &e.scope(CHAT), "kw", 2, "before-policy", AT).await?;
    settings::save_session(
        &e.db,
        &e.tenant,
        2,
        &settings::Session {
            origin: None,
            chat: CHAT,
            module: "points".into(),
            field: "message_points".into(),
            sub: None,
        },
        AT,
    )
    .await?;
    revoke(&e, 2).await?;
    for (i, data) in [
        format!("manage:{CHAT}"),
        format!("m:{CHAT}:spam"),
        format!("f:{CHAT}:spam:enabled"),
        format!("new:kw:{CHAT}"),
        format!("ed:{}:0:view", record.id),
        format!("rxnew:{CHAT}"),
        format!("rxlist:{CHAT}:0"),
        format!("products:{CHAT}"),
        format!("buy:{CHAT}:p"),
    ]
    .iter()
    .enumerate()
    {
        assert!(
            e.handle(&callback(data, 2, 10 + i as i64), AT)
                .await
                .is_err(),
            "{data}"
        );
    }
    assert!(e.handle(&message("80", 2, 2, 30), AT).await.is_err());
    assert!(
        e.handle(&message("/points 50", 2, CHAT, 31), AT)
            .await
            .is_err()
    );
    assert_eq!(points::balance(&e.db, &e.scope(CHAT), 2).await?, 0);
    let settings: points::Settings = e.db.settings(&e.scope(CHAT), "points").await?;
    assert_ne!(settings.message_points, 80);
    assert!(
        e.handle(&message("/start manage_-1001", 2, 2, 32), AT)
            .await
            .is_err()
    );
    assert!(e.handle(&message("/points", 2, CHAT, 33), AT).await.is_ok());
    // Private material ownership is independent of group administration.
    assert!(e.handle(&callback("new:mat:2", 2, 34), AT).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn private_deep_link_cannot_escape_deployment_scope_even_for_an_owner() -> Result<()> {
    let (mut e, api) = setup().await?;
    e.access = Access::restricted([CHAT], [1])?;
    assert!(
        e.handle(&message("/start manage_-9999", 1, 1, 1), AT)
            .await
            .is_err()
    );
    assert!(
        e.handle(&callback("perm:-9999:0:creator", 1, 2), AT)
            .await
            .is_err()
    );
    assert!(api.calls("getChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn queued_manual_actions_recheck_actor_bot_target_policy_and_deadline() -> Result<()> {
    for case in 0..6 {
        let (e, api) = setup().await?;
        let effects = e.handle(&message("/ban 10", 2, CHAT, 1), AT).await?;
        enqueue(&e, &effects).await?;
        let job = e.db.claim_job(&e.tenant, AT).await?.unwrap();
        match case {
            // No longer an administrator of a group that is no owner's
            // either: someone listed operates nothing there.
            0 => {
                api.member(1, json!({"status":"administrator"}));
                api.member(2, json!({"status":"member"}));
            }
            1 => api.member(99, json!({"status":"administrator"})),
            2 => api.member(10, json!({"status":"administrator"})),
            3 => revoke(&e, 2).await?,
            4 => {}
            _ => *api.unavailable.lock().unwrap() = true,
        }
        execute_job_at(&e, &job, if case == 4 { AT + 301 } else { AT + 1 }).await?;
        assert!(api.calls("banChatMember").is_empty(), "case {case}");
        assert_eq!(state(&e, &job.id).await?, "cancelled");
    }
    Ok(())
}

#[tokio::test]
async fn manual_validation_rejects_invalid_targets_and_missing_platform_rights() -> Result<()> {
    let (e, api) = setup().await?;
    // Mistakes in the command: its own hint (the error, shown by `process`).
    for text in ["/ban -5", "/mute 10 0", "/mute 10 525601", "/ban 10 extra"] {
        assert!(
            e.handle(&message(text, 2, CHAT, 1), AT).await.is_err(),
            "{text}"
        );
    }
    // A refusal to an administrator is said, briefly, and nothing is done
    // (09-29 R52: no more silence).
    let refused = |effects: &[Effect], reason: &str| {
        effects.iter().any(|x| {
            x.method == "sendMessage"
                && x.body["text"].as_str().unwrap_or("").contains(reason)
                && x.body["_after_send"]["delete_after"] == 15
        }) && !effects
            .iter()
            .any(|x| matches!(x.method.as_str(), "banChatMember" | "restrictChatMember"))
    };
    for (text, reason) in [
        ("/ban 2", "不能對自己或本機器人"),
        ("/ban 99", "不能對自己或本機器人"),
        ("/ban 1", "不能對群組管理員"),
    ] {
        let effects = e.handle(&message(text, 2, CHAT, 1), AT).await?;
        assert!(refused(&effects, reason), "{text}: {effects:?}");
    }
    // Someone listed bans with the bot's right, whatever their own (1.1);
    // an administrator the owner did not list is told.
    api.member(
        2,
        json!({"status":"administrator","can_promote_members":true}),
    );
    let effects = e.handle(&message("/ban 10", 2, CHAT, 2), AT).await?;
    assert!(
        effects.iter().any(|x| x.method == "banChatMember"),
        "{effects:?}"
    );
    revoke(&e, 2).await?;
    let effects = e.handle(&message("/ban 10", 2, CHAT, 6), AT).await?;
    assert!(refused(&effects, "你沒有權限使用這個指令"), "{effects:?}");
    // Outside a group, and for anyone but an administrator: an error, as
    // before.
    assert!(e.handle(&message("/ban 10", 1, 1, 3), AT).await.is_err());
    let effects = e.handle(&message("/ban 10", 10, CHAT, 5), AT).await?;
    assert!(refused(&effects, "你沒有權限使用這個指令"), "{effects:?}");
    let mut basic = message("/mute 10 5", 1, CHAT, 4);
    basic.message.as_mut().unwrap().chat.kind = "group".into();
    let effects = e.handle(&basic, AT).await?;
    assert!(refused(&effects, "禁言功能需要超級群組"), "{effects:?}");
    Ok(())
}

#[tokio::test]
async fn stale_mute_is_cancelled_and_unmute_uses_current_group_defaults() -> Result<()> {
    let (e, api) = setup().await?;
    let effects = e.handle(&message("/mute 10 1", 2, CHAT, 1), AT).await?;
    enqueue(&e, &effects).await?;
    let job = e.db.claim_job(&e.tenant, AT + 31).await?.unwrap();
    execute_job_at(&e, &job, AT + 31).await?;
    assert_eq!(state(&e, &job.id).await?, "cancelled");
    assert!(api.calls("restrictChatMember").is_empty());
    let effects = e.handle(&message("/unmute 10", 2, CHAT, 2), AT).await?;
    enqueue(&e, &effects).await?;
    *api.permissions.lock().unwrap() =
        Some(json!({"can_send_messages":true,"can_send_photos":false,"can_send_polls":false}));
    drain(&e, AT + 2).await?;
    let calls = api.calls("restrictChatMember");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["permissions"]["can_send_photos"], false);
    assert_eq!(calls[0]["use_independent_chat_permissions"], true);
    let (e, api) = setup().await?;
    let effects = e.handle(&message("/mute 10 1", 2, CHAT, 1), AT).await?;
    enqueue(&e, &effects).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("restrictChatMember")[0]["until_date"], AT + 60);
    Ok(())
}

#[tokio::test]
async fn kick_release_uses_its_confirmed_receipt_after_actor_loses_control() -> Result<()> {
    let (e, api) = setup().await?;
    let effects = e.handle(&message("/kick 10", 2, CHAT, 1), AT).await?;
    enqueue(&e, &effects).await?;
    let ban = e.db.claim_job(&e.tenant, AT).await?.unwrap();
    execute_job_at(&e, &ban, AT).await?;
    delivery::finish(&e.db, &e.tenant, &ban.id, AT).await?;
    api.member(2, json!({"status":"member"}));
    revoke(&e, 2).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("banChatMember").len(), 1);
    let release = api.calls("unbanChatMember");
    assert_eq!(release.len(), 1);
    assert_eq!(release[0]["only_if_banned"], true);
    assert!(release[0].get("_manual_moderation").is_none());
    Ok(())
}

#[tokio::test]
async fn invalid_kick_receipts_and_preexisting_bans_never_authorize_release() -> Result<()> {
    for preexisting in [false, true] {
        let (e, api) = setup().await?;
        let effects = e.handle(&message("/kick 10", 2, CHAT, 1), AT).await?;
        enqueue(&e, &effects).await?;
        if preexisting {
            api.member(10, json!({"status":"kicked"}));
        } else {
            *api.ban_result.lock().unwrap() = Some(json!(false));
        }
        drain(&e, AT).await?;
        assert!(api.calls("unbanChatMember").is_empty());
        if preexisting {
            assert!(api.calls("banChatMember").is_empty());
        } else {
            let uncertain: i64 = sqlx::query_scalar(
                &e.db
                    .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND state='uncertain'"),
            )
            .bind(&e.tenant)
            .fetch_one(&e.db.pool)
            .await?;
            assert_eq!(uncertain, 1);
        }
    }
    Ok(())
}

#[tokio::test]
async fn original_duration_units_work_for_mute_and_timed_ban() -> Result<()> {
    let (e, _) = setup().await?;
    let cases = [
        ("5", 300),
        ("4m", 240),
        ("2h", 7200),
        ("3D", 259200),
        ("1w", 604800),
    ];
    for (index, (input, seconds)) in cases.into_iter().enumerate() {
        for action in ["mute", "ban"] {
            let effects = e
                .handle(
                    &message(&format!("/{action} 10 {input}"), 2, CHAT, index as i64 + 1),
                    AT,
                )
                .await?;
            // The action, the result said once it is done, and the
            // command removed.
            assert_eq!(effects.len(), 3);
            assert_eq!(effects[1].method, "sendMessage");
            assert_eq!(effects[2].method, "deleteMessage");
            assert_eq!(effects[0].body["user_id"], 10);
            assert_eq!(effects[0].body["until_date"], AT + seconds);
        }
    }
    let mute = e.handle(&message("/mute 10", 2, CHAT, 20), AT).await?;
    assert_eq!(mute[0].body["until_date"], AT + 60);
    let permanent = e.handle(&message("/ban 10", 2, CHAT, 21), AT).await?;
    assert!(permanent[0].body.get("until_date").is_none());
    Ok(())
}

#[tokio::test]
async fn invalid_duration_never_falls_back_to_permanent_punishment() -> Result<()> {
    let (e, api) = setup().await?;
    for input in [
        "0",
        "-1",
        "366d",
        "2h30m",
        "9999999999999999999w",
        "0w",
        "1.5h",
        "1s",
        "m",
    ] {
        for action in ["mute", "ban"] {
            assert!(
                e.handle(&message(&format!("/{action} 10 {input}"), 2, CHAT, 1), AT)
                    .await
                    .is_err()
            );
        }
    }
    assert!(
        e.handle(&message("/ban 10 1h extra", 2, CHAT, 2), AT)
            .await
            .is_err()
    );
    assert!(api.calls("banChatMember").is_empty());
    assert!(api.calls("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn timed_ban_deadline_is_preserved_and_late_delivery_is_cancelled() -> Result<()> {
    let (e, api) = setup().await?;
    let effects = e.handle(&message("/ban 10 1m", 2, CHAT, 1), AT).await?;
    enqueue(&e, &effects).await?;
    let job = e.db.claim_job(&e.tenant, AT + 21).await?.unwrap();
    execute_job_at(&e, &job, AT + 21).await?;
    assert_eq!(state(&e, &job.id).await?, "cancelled");
    assert!(api.calls("banChatMember").is_empty());
    let effects = e.handle(&message("/ban 10 2h", 2, CHAT, 2), AT).await?;
    enqueue(&e, &effects).await?;
    drain(&e, AT + 30).await?;
    let calls = api.calls("banChatMember");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["until_date"], AT + 7200);
    assert!(calls[0].get("_manual_moderation").is_none());
    Ok(())
}

#[tokio::test]
async fn reply_duration_is_not_confused_with_target_and_basic_timed_bans_fail() -> Result<()> {
    let (e, _) = setup().await?;
    let mut reply = serde_json::to_value(message("/mute 2h", 2, CHAT, 1))?;
    reply["message"]["reply_to_message"] = json!({
        "message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":10,"first_name":"Member"},"text":"message"
    });
    let effects = e.handle(&serde_json::from_value(reply)?, AT).await?;
    assert_eq!(effects[0].body["user_id"], 10);
    assert_eq!(effects[0].body["until_date"], AT + 7200);
    // The number after a reply is the time, and the notice says how long
    // (09-29 R52): 5000 minutes, about 3 days 11 hours.
    let mut reply = serde_json::to_value(message("/ban 5000", 2, CHAT, 3))?;
    reply["message"]["reply_to_message"] = json!({
        "message_id":51,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":10,"first_name":"Member"},"text":"message"
    });
    let effects = e.handle(&serde_json::from_value(reply)?, AT).await?;
    assert_eq!(effects[0].body["user_id"], 10);
    assert_eq!(effects[0].body["until_date"], AT + 5000 * 60);
    let said = effects[1].body["text"].as_str().unwrap();
    assert!(
        said.contains("Member") && said.contains("5000 分鐘（約 3 天 11 小時）"),
        "{said}"
    );
    // A timed ban needs a supergroup: said, not done.
    let mut basic = message("/ban 10 1h", 2, CHAT, 2);
    basic.message.as_mut().unwrap().chat.kind = "group".into();
    let effects = e.handle(&basic, AT).await?;
    assert!(
        effects.iter().any(|x| x.body["text"]
            .as_str()
            .unwrap_or("")
            .contains("限時封禁需要超級群組")),
        "{effects:?}"
    );
    assert!(!effects.iter().any(|x| x.method == "banChatMember"));
    Ok(())
}

#[tokio::test]
async fn pending_manual_group_close_respects_later_owner_policy() -> Result<()> {
    let (e, api) = setup().await?;
    group::manual(&e, &e.scope(CHAT), 2, 1, true, AT).await?;
    revoke(&e, 2).await?;
    drain(&e, AT).await?;
    assert!(api.calls("setChatPermissions").is_empty());
    let saved: group::State = e.db.settings(&e.scope(CHAT), "group_state").await?;
    assert!(!saved.closed);
    assert!(saved.manual_closed);
    assert!(
        group::verify_current(&e, &e.scope(CHAT), 2, "zh-CN", AT)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn the_list_survives_database_close_and_reopen() -> Result<()> {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| {
        format!(
            "sqlite:///private/tmp/gouer-control-{}.sqlite?mode=rwc",
            uuid::Uuid::new_v4()
        )
    });
    let (mut e, _) = setup_url(&url).await?;
    operators::add(&e.db, &e.tenant, 3, 1, AT).await?;
    e.db.pool.close().await;
    e.db = Database::connect(&url).await?;
    e.db.migrate().await?;
    assert!(e.require_manage(CHAT, 2).await.is_err());
    assert!(e.require_manage(CHAT, 3).await.is_ok());
    assert!(e.require_manage(CHAT, 1).await.is_ok());
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [3]);
    e.db.pool.close().await;
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R52) ------------------------------------------

#[tokio::test]
async fn refused_commands_are_explained_to_administrators_and_results_said() -> Result<()> {
    // The 09-24 「/mute 没反应」: the bot without the right to restrict
    // members. An administrator is told, briefly; the command is removed.
    let (e, api) = setup().await?;
    api.member(
        99,
        json!({"status":"administrator","can_delete_messages":true}),
    );
    for command in [
        "/mute 10 5",
        "/ban 10",
        "/kick 10",
        "/unmute 10",
        "/unban 10",
    ] {
        let effects = e.handle(&message(command, 2, CHAT, 1), AT).await?;
        assert_eq!(effects.len(), 2, "{command}: {effects:?}");
        assert_eq!(effects[0].method, "sendMessage");
        assert!(
            effects[0].body["text"]
                .as_str()
                .unwrap()
                .contains("機器人在目標群組或頻道缺少執行權限"),
            "{command}: {effects:?}"
        );
        assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
        assert_eq!(effects[1].method, "deleteMessage");
    }
    // With its right back, each says what it did, in the group's language,
    // once it is carried out (the notice waits on the action).
    api.member(
        99,
        json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}),
    );
    for (command, said) in [
        ("/mute 10 90", "🔇 已禁言"),
        ("/unmute 10", "🔊 已解除"),
        ("/ban 10", "⛔ 已封禁"),
        ("/unban 10", "✅ 已解除"),
        ("/kick 10", "👢 已踢出"),
    ] {
        let effects = e.handle(&message(command, 2, CHAT, 2), AT).await?;
        let notice = effects
            .iter()
            .find(|x| x.method == "sendMessage")
            .unwrap_or_else(|| panic!("{command}: {effects:?}"));
        let text = notice.body["text"].as_str().unwrap();
        assert!(
            text.starts_with(said) && text.contains("tg://user?id=10"),
            "{text}"
        );
        let at = effects
            .iter()
            .position(|x| x.method == "sendMessage")
            .unwrap();
        assert!(at > 0, "{command}: the action comes first");
    }
    let effects = e.handle(&message("/mute 10 90", 2, CHAT, 3), AT).await?;
    assert!(
        effects[1].body["text"]
            .as_str()
            .unwrap()
            .ends_with("90 分鐘（約 1 小時 30 分鐘）。"),
        "{effects:?}"
    );
    Ok(())
}

#[test]
fn durations_are_spelt_out() {
    use gouer::moderation::manual::spelled;
    for (seconds, zh, en) in [
        (60, "1 分鐘", "1 minute"),
        (300, "5 分鐘", "5 minutes"),
        (
            5400,
            "90 分鐘（約 1 小時 30 分鐘）",
            "90 minutes (about 1 hour 30 minutes)",
        ),
        (7200, "2 小時", "2 hours"),
        (
            300_000,
            "5000 分鐘（約 3 天 11 小時）",
            "5000 minutes (about 3 days 11 hours)",
        ),
        (
            108_000,
            "30 小時（約 1 天 6 小時）",
            "30 hours (about 1 day 6 hours)",
        ),
        (259_200, "3 天", "3 days"),
        (1_209_600, "2 週", "2 weeks"),
    ] {
        assert_eq!(spelled("zh-TW", seconds), zh);
        assert_eq!(spelled("en", seconds), en);
    }
    assert_eq!(spelled("zh-CN", 300_000), "5000 分钟（约 3 天 11 小时）");
}

/// Every right an administrator's record carries, switched on.
fn full_rights() -> serde_json::Value {
    json!({"status":"administrator","is_anonymous":false,"can_manage_chat":true,
        "can_change_info":true,"can_delete_messages":true,"can_restrict_members":true,
        "can_invite_users":true,"can_pin_messages":true,"can_manage_video_chats":true,
        "can_promote_members":true,"can_post_stories":true,"can_edit_stories":true,
        "can_delete_stories":true,"can_manage_topics":true,"can_manage_tags":true,
        "can_send_welcome_messages":true})
}

#[tokio::test]
async fn an_administrator_with_every_right_is_nobody_to_the_bot_unlisted() -> Result<()> {
    // 人群權限分組 (10-10: 「外人群主一率不允許操作，除非他被加進第二群名單」):
    // the platform's rank gives no right to operate the bot. From 10-01 to
    // 10-10 an administrator with every right operated it on no list
    // (全權限管理員, the owner's questionnaire).
    let (e, api) = setup().await?;
    revoke(&e, 2).await?;
    api.member(2, full_rights());
    assert!(e.require_manage(CHAT, 2).await.is_err());
    let mut anonymous = full_rights();
    anonymous["is_anonymous"] = json!(true);
    api.member(2, anonymous);
    assert!(e.require_manage(CHAT, 2).await.is_err());
    api.member(2, full_rights());
    // Neither list is theirs.
    let refused = e.handle(&replying("/addadmin", 2, 9, 30), AT).await?;
    assert!(
        said(&refused).contains("你沒有權限使用這個指令"),
        "{}",
        said(&refused)
    );
    assert!(!operators::listed(&e.db, &e.tenant, 9).await?);
    assert!(
        gouer::moderation::moderators::require_owner(&e, CHAT, 2)
            .await
            .is_err()
    );
    // The rules spare them all the same: that is the platform's record.
    assert!(e.sender_is_admin(CHAT, 2, AT).await?);
    Ok(())
}

#[tokio::test]
async fn someone_listed_changes_a_groups_lists_and_never_the_bots() -> Result<()> {
    let (e, api) = setup().await?;
    // On 授權名單, with whatever rights of the platform's or none.
    for record in [
        json!({"status":"administrator","can_promote_members":true}),
        json!({"status":"member"}),
    ] {
        api.member(2, record);
        assert!(e.require_manage(CHAT, 2).await.is_ok());
        // 處置權限名單 is the group's own: theirs to change.
        assert!(
            gouer::moderation::moderators::require_owner(&e, CHAT, 2)
                .await
                .is_ok()
        );
        // 授權名單 is the bot's: the owners' alone.
        assert!(operators::require_owner(&e, 2).await.is_err());
    }
    api.member(
        2,
        json!({"status":"administrator","can_promote_members":true}),
    );
    let refused = e.handle(&replying("/addadmin", 2, 9, 34), AT).await?;
    assert!(
        said(&refused).contains("只有業主可以增刪授權名單"),
        "{}",
        said(&refused)
    );
    assert!(!operators::listed(&e.db, &e.tenant, 9).await?);
    Ok(())
}
