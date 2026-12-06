//! 保護名單與解除 (10-26, the user: 「業主與他業主認定的白名單的管理員不能
//! 被封鎖與禁言」 and 「解除…直接解鎖所有整臺機器人、整臺伺服器上，這個人
//! 在每個羣組中被封鎖的情況」; 問答: the 授權名單, in every group, ban, kick
//! and mute alike; 解除 lifts the ban, the mute and the blacklist).
//!
//! - The bot's owners and the people on its 授權名單 are never banned,
//!   removed or muted: a command or a reply word is refused, a rule removes
//!   their message and nothing more, and whatever else asked, the send is
//!   held back. Lifting goes on.
//! - At the door nothing holds them: no blacklist, no challenge.
//! - 解除: an owner types a member's number in the private chat, sees where
//!   they are banned or muted, and confirms within a minute; each group's
//!   ban and mute are lifted, and the blacklist entry with them.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        amnesty,
        api::{ApiError, BotApi},
        engine::Engine,
        operators, settings,
    },
    db::Database,
    model::{Effect, Update},
    moderation::{
        protection,
        rules::{Penalty, WarnSettings, WordsSettings},
        warnings,
    },
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// The bot's two owners (GOUER_OWNER_USERS of this test binary).
const OWNER: i64 = 7_700_001;
const OWNER2: i64 = 7_700_002;
/// On the bot's 授權名單, a plain member of every group.
const STAFF: i64 = 7_700_007;
/// On no list.
const MEMBER: i64 = 7_700_012;
/// On no list either, each for one test that writes the blacklist: on
/// PostgreSQL every test shares the one table, which has no bot column.
const ARRIVING: i64 = 7_700_013;
const PARDONED: i64 = 7_700_014;
const HOST: i64 = 7_700_050;
/// The owner's groups; HOST's group, where the owner is a plain member; a
/// group the bot is out of.
const HOME: i64 = -1_007_700_001;
const SECOND: i64 = -1_007_700_002;
const OUTSIDE: i64 = -1_007_700_003;
const GONE: i64 = -1_007_700_004;
const REFUSAL: &str = "不能封禁、踢出或禁言業主與授權名單上的人";

fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe {
        std::env::set_var("GOUER_OWNER_USERS", format!("{OWNER},{OWNER2}"));
    });
}

/// Member records by (chat, user) as the platform has them; anyone not
/// named is a plain member, the bot an administrator that may ban. The
/// platform refuses to answer for a group in `out`.
#[derive(Default)]
struct Api {
    members: Mutex<HashMap<(i64, i64), Value>>,
    out: Mutex<Vec<i64>>,
    calls: Mutex<Vec<(String, Value)>>,
}
impl Api {
    fn set(&self, chat: i64, user: i64, record: Value) {
        let mut record = record;
        record["user"] = json!({"id":user});
        self.members.lock().unwrap().insert((chat, user), record);
    }
    fn record(&self, chat: i64, user: i64) -> Value {
        if let Some(record) = self.members.lock().unwrap().get(&(chat, user)) {
            return record.clone();
        }
        if user == BOT {
            return json!({"status":"administrator","user":{"id":BOT},
                "can_restrict_members":true,"can_delete_messages":true,
                "can_invite_users":true,"can_pin_messages":true});
        }
        json!({"status":"member","user":{"id":user}})
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, body)| body.clone())
            .collect()
    }
    fn clear(&self) {
        self.calls.lock().unwrap().clear();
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
        if chat < 0 && self.out.lock().unwrap().contains(&chat) {
            return Err(ApiError::Rejected {
                code: 403,
                retry_after: None,
            });
        }
        Ok(match method {
            "getChatMember" => self.record(chat, body["user_id"].as_i64().unwrap_or(0)),
            "getChat" => json!({"id":chat,"type":"supergroup","title":"Group",
                "permissions":{"can_send_messages":true,"can_send_photos":false}}),
            "getChatAdministrators" => {
                let mut admins: Vec<Value> = self
                    .members
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|((c, _), r)| {
                        *c == chat
                            && matches!(r["status"].as_str(), Some("creator" | "administrator"))
                    })
                    .map(|(_, r)| r.clone())
                    .collect();
                admins.push(self.record(chat, BOT));
                Value::Array(admins)
            }
            "getChatMemberCount" => json!(3),
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":chat}}),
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
    api.set(HOME, OWNER, json!({"status":"creator"}));
    api.set(SECOND, OWNER, json!({"status":"creator"}));
    api.set(OUTSIDE, HOST, json!({"status":"creator"}));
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
    for (chat, title) in [(HOME, "家"), (SECOND, "二群"), (OUTSIDE, "外人群")] {
        e.bind(chat, OWNER).await?;
        sqlx::query(
            &e.db
                .sql("UPDATE chats SET title=? WHERE tenant=? AND chat_id=?"),
        )
        .bind(title)
        .bind(&e.tenant)
        .bind(chat)
        .execute(&e.db.pool)
        .await?;
    }
    // A group the bot was in and is no longer: the platform will not say.
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id,active) VALUES (?,?,'supergroup','已離開',?,1)",
    ))
    .bind(&e.tenant)
    .bind(GONE)
    .bind(OWNER)
    .execute(&e.db.pool)
    .await?;
    api.out.lock().unwrap().push(GONE);
    operators::add(&e.db, &e.tenant, STAFF, OWNER, AT).await?;
    for user in [OWNER, OWNER2, STAFF, MEMBER] {
        let person: gouer::model::User =
            serde_json::from_value(json!({"id":user,"first_name":format!("U{}", user % 100)}))?;
        e.db.save_user(&e.tenant, &person).await?;
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    api.clear();
    Ok((e, api))
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":"Owner"},"text":text}})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":from,"first_name":"Owner"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// `actor` says `text` in `chat`.
fn said(text: &str, actor: i64, chat: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "from":{"id":actor,"first_name":"Actor"},"chat":{"id":chat,"type":"supergroup","title":"G"},"text":text}}))
    .unwrap()
}
/// `actor` says `text` in `chat`, in reply to a message of `to`.
fn replying(text: &str, actor: i64, chat: i64, to: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "from":{"id":actor,"first_name":"Actor"},"chat":{"id":chat,"type":"supergroup","title":"G"},"text":text,
        "reply_to_message":{"message_id":id - 1,"date":AT,"chat":{"id":chat,"type":"supergroup"},
        "from":{"id":to,"is_bot":false,"first_name":"Target"},"text":"hi"}}}))
    .unwrap()
}
/// `user` arrives in `chat`.
fn joined(id: i64, chat: i64, user: i64) -> Update {
    let who = json!({"id":user,"first_name":"New"});
    serde_json::from_value(json!({"update_id":id,"chat_member":{
        "chat":{"id":chat,"type":"supergroup","title":"G"},"from":who.clone(),"date":AT,
        "old_chat_member":{"status":"left","user":who.clone()},
        "new_chat_member":{"status":"member","user":who}}}))
    .unwrap()
}
fn methods(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|x| x.method.as_str()).collect()
}
fn text(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn callbacks(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|x| x.body["reply_markup"]["inline_keyboard"].as_array())
        .flatten()
        .filter_map(|row| row.as_array())
        .flatten()
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
async fn drain(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..100 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("job queue did not drain")
}
async fn enqueue(e: &Engine, id: &str, effect: Effect) -> Result<()> {
    let chat = effect.body["chat_id"].as_i64().unwrap();
    e.db.enqueue(
        &format!("{}:{id}", e.tenant),
        &e.scope(chat),
        "telegram",
        &serde_json::to_value(effect)?,
        AT,
    )
    .await
}
async fn job_state(e: &Engine, id: &str) -> Result<(String, String)> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT state,last_error FROM jobs WHERE tenant=? AND id=?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:{id}", e.tenant))
    .fetch_one(&e.db.pool)
    .await?)
}
async fn shared_blacklist(e: &Engine, user: i64, source_tenant: &str) -> Result<()> {
    sqlx::query(&e.db.sql(
        "INSERT INTO blacklist (scope,user_id,reason,added_by,created_at,active,source_tenant,source_chat,source_test) VALUES ('shared',?,'reaction_review',?,?,1,?,?,'t')",
    ))
    .bind(user)
    .bind(OWNER)
    .bind(AT)
    .bind(source_tenant)
    .bind(HOME)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}
async fn blacklisted(e: &Engine, user: i64) -> Result<bool> {
    let active: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM blacklist WHERE user_id=? AND active=1 AND scope='shared'"),
    )
    .bind(user)
    .fetch_one(&e.db.pool)
    .await?;
    Ok(active > 0)
}
async fn clear_blacklist(e: &Engine, users: &[i64]) -> Result<()> {
    // PostgreSQL's test database is shared by every test: no row left over.
    for user in users {
        sqlx::query(&e.db.sql("DELETE FROM blacklist WHERE user_id=?"))
            .bind(*user)
            .execute(&e.db.pool)
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn who_is_protected() -> Result<()> {
    let (e, _) = setup().await?;
    for user in [OWNER, OWNER2, STAFF] {
        assert!(e.protects(user).await?, "{user}");
    }
    assert!(!e.protects(MEMBER).await?);
    assert!(!e.protects(HOST).await?);
    // Off the list, not protected any more.
    operators::remove(&e.db, &e.tenant, STAFF).await?;
    assert!(!e.protects(STAFF).await?);
    assert!(protection::refusal("zh-CN").contains("业主"));
    Ok(())
}

/// A command or a reply word that would ban, remove or mute one of them is
/// refused, wherever it is said; lifting is not; anyone else is acted on.
#[tokio::test]
async fn commands_and_words_do_not_ban_kick_or_mute_them() -> Result<()> {
    let (e, _) = setup().await?;
    let refused = |effects: &[Effect]| {
        text(effects).contains(REFUSAL)
            && !effects.iter().any(|x| {
                matches!(
                    x.method.as_str(),
                    "banChatMember" | "restrictChatMember" | "unbanChatMember"
                )
            })
    };
    // The reply words, on where they are said (補五十一: off by default).
    for chat in [HOME, SECOND, OUTSIDE] {
        e.db.put_settings(
            &e.scope(chat),
            "warn",
            &WarnSettings {
                enabled: true,
                ..Default::default()
            },
        )
        .await?;
    }
    let mut id = 100;
    for (chat, actor, target) in [
        (HOME, OWNER, STAFF),
        (SECOND, OWNER, STAFF),
        // In someone else's group the owner is a plain member: still
        // never banned (the other owner asks).
        (OUTSIDE, OWNER2, OWNER),
        (OUTSIDE, OWNER, STAFF),
    ] {
        for command in ["/ban", "/kick", "/mute"] {
            id += 1;
            let line = if command == "/mute" {
                format!("{command} {target} 10m")
            } else {
                format!("{command} {target}")
            };
            let effects = e.handle(&said(&line, actor, chat, id), AT).await?;
            assert!(refused(&effects), "{line} in {chat}: {effects:?}");
        }
        for word in ["封", "禁10"] {
            id += 2;
            let effects = e
                .handle(&replying(word, actor, chat, target, id), AT)
                .await?;
            assert!(refused(&effects), "{word} in {chat}: {effects:?}");
        }
    }
    // Lifting goes on.
    let effects = e
        .handle(&said(&format!("/unban {STAFF}"), OWNER, HOME, 200), AT)
        .await?;
    assert!(
        methods(&effects).contains(&"unbanChatMember"),
        "{effects:?}"
    );
    let effects = e
        .handle(&said(&format!("/unmute {STAFF}"), OWNER, HOME, 201), AT)
        .await?;
    assert!(
        methods(&effects).contains(&"restrictChatMember"),
        "{effects:?}"
    );
    // Anyone else is banned as before.
    let effects = e
        .handle(&said(&format!("/ban {MEMBER}"), OWNER, HOME, 202), AT)
        .await?;
    assert!(methods(&effects).contains(&"banChatMember"), "{effects:?}");
    // Off the list, they are anyone.
    operators::remove(&e.db, &e.tenant, STAFF).await?;
    let effects = e
        .handle(&said(&format!("/ban {STAFF}"), OWNER, HOME, 203), AT)
        .await?;
    assert!(methods(&effects).contains(&"banChatMember"), "{effects:?}");
    Ok(())
}

/// 警告 counts on them as on anyone; at the limit their messages go and
/// nothing more, the count starting over.
#[tokio::test]
async fn a_warning_counts_but_its_limit_bans_nobody_protected() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(HOME),
        "warn",
        &WarnSettings {
            enabled: true,
            limit: 2,
            notice_after: 0,
            ..Default::default()
        },
    )
    .await?;
    let first = e
        .handle(&replying("警告", OWNER, HOME, STAFF, 301), AT)
        .await?;
    assert!(text(&first).contains("(1/2)"), "{first:?}");
    let second = e
        .handle(&replying("警告", OWNER, HOME, STAFF, 303), AT)
        .await?;
    assert!(
        text(&second).contains("(2/2)，達到上限，已刪除訊息"),
        "{second:?}"
    );
    assert!(!methods(&second).contains(&"banChatMember"));
    assert_eq!(warnings::count_at(&e, &e.scope(HOME), STAFF, AT).await?, 0);
    // A member at the limit is banned, as before.
    for id in [305, 307] {
        let effects = e
            .handle(&replying("警告", OWNER, HOME, MEMBER, id), AT)
            .await?;
        if id == 307 {
            assert!(methods(&effects).contains(&"banChatMember"), "{effects:?}");
        }
    }
    Ok(())
}

/// A rule removes their message as anyone's, and does nothing more: no
/// ban, no mute, and a notice that says so.
#[tokio::test]
async fn rules_remove_their_message_and_nothing_more() -> Result<()> {
    let (e, _) = setup().await?;
    let words = |penalty: Penalty, warn_limit: i64| WordsSettings {
        enabled: true,
        words: vec!["spam".into()],
        penalty,
        warn_limit,
        warn_action: Penalty::Mute,
        notice_after: 0,
        notify_private: false,
        ..Default::default()
    };
    for penalty in [Penalty::Ban, Penalty::Kick, Penalty::Mute] {
        e.db.put_settings(&e.scope(HOME), "words", &words(penalty.clone(), 3))
            .await?;
        let effects = e.handle(&said("spam", STAFF, HOME, 401), AT).await?;
        assert_eq!(methods(&effects), ["deleteMessage"], "{penalty:?}");
        let effects = e.handle(&said("spam", MEMBER, HOME, 402), AT).await?;
        assert!(methods(&effects).len() > 1, "{penalty:?}: {effects:?}");
    }
    // A warning at its limit: the message goes, the notice says only that.
    e.db.put_settings(&e.scope(HOME), "words", &words(Penalty::Warn, 1))
        .await?;
    let effects = e.handle(&said("spam", STAFF, HOME, 403), AT).await?;
    assert!(!methods(&effects).contains(&"restrictChatMember"));
    assert!(
        text(&effects).contains("達到上限，已刪除訊息"),
        "{effects:?}"
    );
    Ok(())
}

/// Whatever asked for it, a ban, a removal or a mute of one of them is held
/// back just before it is sent, and whatever follows it with it; lifting
/// is sent; anyone else is acted on.
#[tokio::test]
async fn nothing_sent_bans_kicks_or_mutes_them() -> Result<()> {
    let (e, api) = setup().await?;
    let mute = |user: i64| {
        Effect::new(
            "restrictChatMember",
            json!({"chat_id":HOME,"user_id":user,"permissions":{"can_send_messages":false},"until_date":AT + 600}),
        )
    };
    enqueue(
        &e,
        "ban-staff",
        Effect::new("banChatMember", json!({"chat_id":HOME,"user_id":STAFF})),
    )
    .await?;
    enqueue(&e, "mute-owner", mute(OWNER)).await?;
    enqueue(
        &e,
        "kick-owner",
        Effect::new("unbanChatMember", json!({"chat_id":HOME,"user_id":OWNER})),
    )
    .await?;
    enqueue(
        &e,
        "unban-staff",
        Effect::new(
            "unbanChatMember",
            json!({"chat_id":HOME,"user_id":STAFF,"only_if_banned":true}),
        ),
    )
    .await?;
    enqueue(
        &e,
        "restore-staff",
        Effect::new(
            "restrictChatMember",
            json!({"chat_id":HOME,"user_id":STAFF,"permissions":{"can_send_messages":true}}),
        ),
    )
    .await?;
    enqueue(&e, "mute-member", mute(MEMBER)).await?;
    drain(&e, AT).await?;
    for id in ["ban-staff", "mute-owner", "kick-owner"] {
        assert_eq!(
            job_state(&e, id).await?,
            ("cancelled".into(), "protected member".into()),
            "{id}"
        );
    }
    assert!(api.calls("banChatMember").is_empty());
    let unbans = api.calls("unbanChatMember");
    assert_eq!(unbans.len(), 1);
    assert_eq!(unbans[0]["only_if_banned"], true);
    let mut restricted: Vec<i64> = api
        .calls("restrictChatMember")
        .iter()
        .map(|b| b["user_id"].as_i64().unwrap())
        .collect();
    restricted.sort();
    assert_eq!(restricted, [STAFF, MEMBER]);
    let spared: i64 =
        sqlx::query_scalar(&e.db.sql(
            "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='protected_member_spared'",
        ))
        .bind(&e.tenant)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(spared, 3);

    // A notice that waits on a held-back ban goes with it.
    let (e, api) = setup().await?;
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &format!("{}:chain", e.tenant),
        &e.tenant,
        &[
            Effect::new("banChatMember", json!({"chat_id":HOME,"user_id":STAFF})),
            Effect::message(HOME, "已封禁"),
        ],
        AT,
    )
    .await?;
    tx.commit().await?;
    drain(&e, AT).await?;
    assert!(api.calls("banChatMember").is_empty());
    assert!(api.calls("sendMessage").is_empty());
    Ok(())
}

/// Nothing at the door holds them: no blacklist, no challenge.
#[tokio::test]
async fn the_door_holds_none_of_them() -> Result<()> {
    let (e, _) = setup().await?;
    clear_blacklist(&e, &[STAFF, ARRIVING]).await?;
    let mut verification = settings::defaults("verification").unwrap();
    verification["enabled"] = json!(true);
    verification["block_blacklist"] = json!(true);
    e.db.put_settings(&e.scope(HOME), "verification", &verification)
        .await?;
    shared_blacklist(&e, STAFF, &e.tenant).await?;
    shared_blacklist(&e, ARRIVING, &e.tenant).await?;
    let staff = e.handle(&joined(501, HOME, STAFF), AT).await?;
    assert!(!methods(&staff).contains(&"banChatMember"), "{staff:?}");
    let decided: Option<String> = sqlx::query_scalar(&e.db.sql(
        "SELECT source FROM verification_decisions WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&e.tenant)
    .bind(HOME)
    .bind(STAFF)
    .fetch_optional(&e.db.pool)
    .await?;
    assert_eq!(decided.as_deref(), Some("protected"));
    let member = e.handle(&joined(502, HOME, ARRIVING), AT).await?;
    assert!(methods(&member).contains(&"banChatMember"), "{member:?}");
    clear_blacklist(&e, &[STAFF, ARRIVING]).await?;
    Ok(())
}

/// 解除: the owner types a number, sees where the member is banned or
/// muted, and confirms within a minute; each group's ban and mute are
/// lifted (each on that group's moderation log), and the blacklist entry.
#[tokio::test]
async fn amnesty_lifts_a_member_everywhere_once_confirmed() -> Result<()> {
    let (e, api) = setup().await?;
    clear_blacklist(&e, &[PARDONED]).await?;
    api.set(HOME, PARDONED, json!({"status":"kicked","until_date":0}));
    api.set(
        SECOND,
        PARDONED,
        json!({"status":"restricted","is_member":true,"can_send_messages":false,"until_date":0}),
    );
    shared_blacklist(&e, PARDONED, &e.tenant).await?;

    // Not the owners'.
    let refused = e.handle(&private(600, STAFF, "/amnesty"), AT).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|x| x.to_string().contains("只限業主")),
        "{refused:?}"
    );
    // The prompt, then a number typed.
    let prompt = e.handle(&private(601, OWNER, "/amnesty"), AT).await?;
    assert!(
        text(&prompt).contains("請發送要解除的使用者編號"),
        "{prompt:?}"
    );
    let wrong = e.handle(&private(602, OWNER, "@someone"), AT).await?;
    assert!(text(&wrong).contains("請發送純數字"), "{wrong:?}");
    let preview = e
        .handle(&private(603, OWNER, &PARDONED.to_string()), AT)
        .await?;
    let shown = text(&preview);
    assert!(shown.contains("解除封禁：家"), "{shown}");
    assert!(shown.contains("解除禁言：二群"), "{shown}");
    assert!(shown.contains("移出黑名單"), "{shown}");
    assert!(
        shown.contains("查不到（機器人不在群裡或不是管理員）：已離開"),
        "{shown}"
    );
    assert!(shown.contains("共查了 4 個群"), "{shown}");
    let go = callbacks(&preview)
        .into_iter()
        .find(|c| c.ends_with(":go"))
        .expect("a confirmation");
    // Nothing is lifted before the confirmation.
    assert!(api.calls("unbanChatMember").is_empty());
    assert!(blacklisted(&e, PARDONED).await?);

    let done = e.handle(&click(604, OWNER, &go), AT + 10).await?;
    assert!(
        text(&done).contains("解除封禁 1 個群、解除禁言 1 個群、已移出黑名單"),
        "{done:?}"
    );
    drain(&e, AT + 10).await?;
    let unbans = api.calls("unbanChatMember");
    assert_eq!(unbans.len(), 1);
    assert_eq!(unbans[0]["chat_id"], HOME);
    assert_eq!(unbans[0]["only_if_banned"], true);
    let restored = api.calls("restrictChatMember");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["chat_id"], SECOND);
    assert_eq!(restored[0]["permissions"]["can_send_messages"], true);
    assert!(!blacklisted(&e, PARDONED).await?);
    // On each group's moderation log as the owner's, source 解除.
    let logged: Vec<(i64, i64, String, String)> = sqlx::query_as(&e.db.sql(
        "SELECT chat_id,actor,action,detail FROM moderation_log WHERE tenant=? AND target=? ORDER BY chat_id",
    ))
    .bind(&e.tenant)
    .bind(PARDONED)
    .fetch_all(&e.db.pool)
    .await?;
    assert_eq!(logged.len(), 2, "{logged:?}");
    for (_, actor, _, detail) in &logged {
        assert_eq!(*actor, OWNER);
        assert!(detail.contains("\"source\":\"amnesty\""), "{detail}");
    }
    let audited: i64 =
        sqlx::query_scalar(&e.db.sql(
            "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='amnesty' AND user_id=?",
        ))
        .bind(&e.tenant)
        .bind(OWNER)
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(audited, 1);
    // A second press finds nothing to confirm.
    let again = e.handle(&click(605, OWNER, &go), AT + 11).await?;
    assert!(text(&again).contains("這份預覽已經失效"), "{again:?}");

    // A minute gone: the number again.
    let preview = e
        .handle(
            &private(606, OWNER, &format!("/amnesty {PARDONED}")),
            AT + 100,
        )
        .await?;
    let go = callbacks(&preview)
        .into_iter()
        .find(|c| c.ends_with(":go"))
        .expect("a confirmation");
    let late = e
        .handle(
            &click(607, OWNER, &go),
            AT + 100 + amnesty::CONFIRM_SECONDS + 1,
        )
        .await?;
    assert!(text(&late).contains("確認逾時"), "{late:?}");
    clear_blacklist(&e, &[PARDONED]).await?;
    Ok(())
}

/// Nothing to lift: said, and nothing to confirm.
#[tokio::test]
async fn amnesty_of_someone_held_nowhere_says_so() -> Result<()> {
    let (e, api) = setup().await?;
    let preview = e
        .handle(&private(700, OWNER, &format!("/amnesty {HOST}")), AT)
        .await?;
    // One group would not say: not said to be held nowhere.
    assert!(
        text(&preview).contains("機器人能解除的群裡，他都沒有被封禁或禁言，也不在黑名單上"),
        "{preview:?}"
    );
    assert!(!callbacks(&preview).iter().any(|c| c.ends_with(":go")));
    // Every group answered: held nowhere.
    api.out.lock().unwrap().clear();
    let preview = e
        .handle(&private(701, OWNER, &format!("/amnesty {HOST}")), AT)
        .await?;
    assert!(
        text(&preview).contains("他目前沒有在任何群被封禁或禁言，也不在黑名單上"),
        "{preview:?}"
    );
    Ok(())
}

/// Where the bot may not ban users it cannot lift: shown, and left alone.
#[tokio::test]
async fn amnesty_names_the_groups_it_cannot_lift() -> Result<()> {
    let (e, api) = setup().await?;
    api.set(HOME, MEMBER, json!({"status":"kicked","until_date":0}));
    api.set(SECOND, MEMBER, json!({"status":"kicked","until_date":0}));
    api.set(
        SECOND,
        BOT,
        json!({"status":"administrator","can_restrict_members":false,"can_delete_messages":true}),
    );
    let preview = e
        .handle(&private(800, OWNER, &format!("/amnesty {MEMBER}")), AT)
        .await?;
    let shown = text(&preview);
    assert!(shown.contains("解除封禁：家"), "{shown}");
    assert!(
        shown.contains("沒有「封鎖使用者」權限，解不了：二群"),
        "{shown}"
    );
    let go = callbacks(&preview)
        .into_iter()
        .find(|c| c.ends_with(":go"))
        .expect("a confirmation");
    e.handle(&click(801, OWNER, &go), AT + 1).await?;
    drain(&e, AT + 1).await?;
    let unbans = api.calls("unbanChatMember");
    assert_eq!(unbans.len(), 1);
    assert_eq!(unbans[0]["chat_id"], HOME);
    Ok(())
}

/// The owners' menu has 解除; the 授權名單 page leads to it.
#[tokio::test]
async fn the_owners_find_amnesty() -> Result<()> {
    let (e, _) = setup().await?;
    let page = e.handle(&private(900, OWNER, "/admins"), AT).await?;
    assert!(
        callbacks(&page).contains(&format!("{}0:new", amnesty::PREFIX)),
        "{page:?}"
    );
    let prompt = e
        .handle(&click(901, OWNER, &format!("{}0:new", amnesty::PREFIX)), AT)
        .await?;
    assert!(
        text(&prompt).contains("請發送要解除的使用者編號"),
        "{prompt:?}"
    );
    let help = e.handle(&private(902, OWNER, "/help"), AT).await?;
    assert!(text(&help).contains("/amnesty 解除（特赦）"), "{help:?}");
    Ok(())
}

/// 閃退屏蔽 bans whoever leaves soon after joining; never one of them.
#[tokio::test]
async fn a_quick_leave_bans_none_of_them() -> Result<()> {
    use gouer::{content::welcome::Left, moderation::members};
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(HOME),
        "quickleave",
        &members::QuickLeave {
            enabled: true,
            minutes: 5,
            deduct_invites: false,
        },
    )
    .await?;
    let visit = Left {
        joined: AT - 30,
        cycle: "c1".into(),
    };
    let scope = e.scope(HOME);
    let staff = members::quick_leave(&e, &scope, STAFF, STAFF, &visit, AT).await?;
    assert!(staff.is_empty(), "{staff:?}");
    let member = members::quick_leave(&e, &scope, MEMBER, MEMBER, &visit, AT).await?;
    assert_eq!(methods(&member), ["banChatMember"]);
    Ok(())
}
