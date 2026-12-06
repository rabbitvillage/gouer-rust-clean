//! Reply-based moderation (A4): warn and ban words typed as a reply.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
    moderation::{rules::WarnSettings, warnings},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const ADMIN: i64 = 2;
const WEAK_ADMIN: i64 = 3;
const MEMBER: i64 = 42;

#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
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
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap();
                self.members.lock().unwrap().get(&user).cloned().unwrap_or_else(|| match user {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN | 99 => json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":user}}),
                    WEAK_ADMIN => json!({"status":"administrator","can_delete_messages":true,"user":{"id":user}}),
                    _ => json!({"status":"member","user":{"id":user}}),
                })
            }
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"Test group"}),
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
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    // The administrator ADMIN is on 授權名單 (1.1); WEAK_ADMIN is not.
    gouer::bot::operators::add(&e.db, &e.tenant, ADMIN, OWNER, AT).await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    Ok((e, api))
}
fn reply(id: i64, from: i64, text: &str, target: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":from,"first_name":"Actor"},"text":text,
        "reply_to_message":{"message_id":50,"date":AT-1,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":target,"first_name":"Ta<rget"},"text":"hi"}}})).unwrap()
}
fn private_click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),
        "from":{"id":from,"first_name":"Owner"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},
        "from":{"id":99,"is_bot":true},"text":"menu"}}}),
    )
    .unwrap()
}
fn text_of(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter(|e| e.method == "sendMessage")
        .map(|e| e.body["text"].as_str().unwrap_or("").to_owned())
        .collect::<Vec<_>>()
        .join("|")
}
fn bans(effects: &[Effect]) -> Vec<i64> {
    effects
        .iter()
        .filter(|e| e.method == "banChatMember")
        .map(|e| e.body["user_id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn warnings_count_up_and_ban_at_the_limit() -> Result<()> {
    let (e, _) = setup().await?;
    for n in 1..=2 {
        let effects = e.handle(&reply(n, ADMIN, "警告", MEMBER), AT).await?;
        let text = text_of(&effects);
        assert!(text.contains(&format!("({n}/3)")), "{text}");
        assert!(text.contains("Ta&lt;rget"));
        assert!(text.contains("tg://user?id=42"));
        assert!(bans(&effects).is_empty());
        assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, n);
    }
    let effects = e.handle(&reply(3, ADMIN, "警告", MEMBER), AT).await?;
    let text = text_of(&effects);
    assert!(text.contains("(3/3)") && text.contains("已封禁"), "{text}");
    assert_eq!(bans(&effects), vec![MEMBER]);
    assert!(
        effects
            .iter()
            .any(|x| x.body.get("_manual_moderation").is_some())
    );
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    // Another member starts from zero.
    let effects = e.handle(&reply(4, OWNER, "警告", 43), AT).await?;
    assert!(text_of(&effects).contains("(1/3)"));
    Ok(())
}

#[tokio::test]
async fn ban_word_bans_at_once_and_words_are_configurable() -> Result<()> {
    let (e, _) = setup().await?;
    let effects = e.handle(&reply(1, ADMIN, "封", MEMBER), AT).await?;
    assert_eq!(bans(&effects), vec![MEMBER]);
    assert!(text_of(&effects).contains("已被封禁"));
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            warn_word: "warn".into(),
            ban_word: "gtfo".into(),
            limit: 1,
            ..Default::default()
        },
    )
    .await?;
    assert!(
        e.handle(&reply(2, ADMIN, "封", MEMBER), AT)
            .await?
            .is_empty()
    );
    let effects = e.handle(&reply(3, ADMIN, "warn", MEMBER), AT).await?;
    assert!(text_of(&effects).contains("(1/1)"));
    assert_eq!(bans(&effects), vec![MEMBER]);
    Ok(())
}

#[tokio::test]
async fn unauthorized_or_disabled_words_are_ordinary_chat_and_protected_targets_are_refused()
-> Result<()> {
    let (e, api) = setup().await?;
    // Members: ordinary chat, nothing happens.
    assert!(
        e.handle(&reply(1, MEMBER, "警告", 43), AT)
            .await?
            .is_empty()
    );
    // An administrator the owner did not list is told so (1.1), briefly.
    for (id, word) in [(2, "警告"), (3, "封")] {
        let effects = e.handle(&reply(id, WEAK_ADMIN, word, MEMBER), AT).await?;
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert!(
            text_of(&effects).contains("你沒有業主的授權"),
            "{effects:?}"
        );
        assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
        assert!(bans(&effects).is_empty());
    }
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    // Listed, the same administrator, who may not restrict members, warns
    // with the bot's right.
    gouer::bot::operators::add(&e.db, &e.tenant, WEAK_ADMIN, OWNER, AT).await?;
    let effects = e.handle(&reply(8, WEAK_ADMIN, "警告", 44), AT).await?;
    assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    // The bot without that right: the admin is told what to enable.
    api.members.lock().unwrap().insert(
        99,
        json!({"status":"administrator","can_delete_messages":true,"user":{"id":99}}),
    );
    let effects = e.handle(&reply(7, ADMIN, "警告", MEMBER), AT).await?;
    assert!(text_of(&effects).contains("機器人需要「封鎖使用者」管理權限"));
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    api.members.lock().unwrap().remove(&99);
    // Not a reply: nothing.
    let plain: Update = serde_json::from_value(
        json!({"update_id":4,"message":{"message_id":4,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":ADMIN,"first_name":"A"},"text":"警告"}}),
    )?;
    assert!(e.handle(&plain, AT).await?.is_empty());
    // Targeting an administrator is refused with a notice, no counter.
    let effects = e.handle(&reply(5, ADMIN, "警告", OWNER), AT).await?;
    assert!(bans(&effects).is_empty());
    assert_eq!(effects.len(), 1);
    assert_eq!(warnings::count(&e, &e.scope(CHAT), OWNER).await?, 0);
    // Disabled module: nothing done; the administrator, who may use the
    // words, is told it is off (補五十一).
    e.db.put_settings(&e.scope(CHAT), "warn", &WarnSettings::default())
        .await?;
    let effects = e.handle(&reply(6, ADMIN, "警告", MEMBER), AT).await?;
    assert!(
        text_of(&effects).contains("本群未開啟回覆式處置"),
        "{effects:?}"
    );
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    Ok(())
}

/// 補五十一 (10-19): with reply moderation off, whoever may use the words
/// is told so, briefly, and nothing is done; anyone else is just chatting.
#[tokio::test]
async fn words_while_reply_moderation_is_off_tell_those_who_may_use_them() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "warn", &WarnSettings::default())
        .await?;
    // A member on the group's moderator list, not an administrator.
    gouer::moderation::moderators::add(&e.db, &e.scope(CHAT), 43, OWNER, AT).await?;
    let off = "本群未開啟回覆式處置";
    // The owner, the authorized administrator, the listed member: every
    // word of the module, each told once, the notice gone after 15 seconds.
    for (id, from, word) in [
        (1, OWNER, "警告"),
        (2, OWNER, "封"),
        (3, ADMIN, "解"),
        (4, ADMIN, "禁10"),
        (5, 43, "封"),
    ] {
        let effects = e.handle(&reply(id, from, word, MEMBER), AT).await?;
        assert_eq!(effects.len(), 1, "{word}: {effects:?}");
        assert!(text_of(&effects).contains(off), "{word}: {effects:?}");
        assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
    }
    // Nothing was done to the member.
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    assert!(!api.calls.lock().unwrap().iter().any(|(method, _)| {
        matches!(
            method.as_str(),
            "banChatMember" | "restrictChatMember" | "unbanChatMember"
        )
    }));
    // A member, and an administrator the owners gave nothing: chat, as before.
    assert!(e.handle(&reply(6, MEMBER, "封", 44), AT).await?.is_empty());
    assert!(
        e.handle(&reply(7, WEAK_ADMIN, "封", MEMBER), AT)
            .await?
            .is_empty()
    );
    // Not a reply, a word that is not the module's: nothing.
    let plain: Update = serde_json::from_value(
        json!({"update_id":8,"message":{"message_id":8,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":OWNER,"first_name":"O"},"text":"封"}}),
    )?;
    assert!(e.handle(&plain, AT).await?.is_empty());
    assert!(
        e.handle(&reply(9, OWNER, "封吧", MEMBER), AT)
            .await?
            .is_empty()
    );
    // By mention too: the owner told, a member not.
    e.handle(&group_text(10, MEMBER, "member_one", "hi", json!([])), AT)
        .await?;
    let effects = e
        .handle(
            &group_text(11, OWNER, "", "封 @member_one", mention_at(2, 11)),
            AT,
        )
        .await?;
    assert!(text_of(&effects).contains(off), "{effects:?}");
    assert!(
        e.handle(
            &group_text(12, 44, "", "警告 @member_one", mention_at(3, 11)),
            AT
        )
        .await?
        .is_empty()
    );
    // A word the group made a 群組命令 alias (示範群G 10-19: 「解」 for
    // /unban) is the command, as before: no notice in its way.
    e.db.put_settings(
        &e.scope(CHAT),
        "commands",
        &json!({"hidden":[],"aliases":{"解":"unban"}}),
    )
    .await?;
    let effects = e.handle(&reply(14, OWNER, "解", MEMBER), AT).await?;
    assert!(!text_of(&effects).contains(off), "{effects:?}");
    assert!(
        effects
            .iter()
            .any(|effect| effect.method == "unbanChatMember"),
        "{effects:?}"
    );
    // Turned on, the same word acts as it always did.
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let effects = e.handle(&reply(13, OWNER, "警告", MEMBER), AT).await?;
    assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    assert!(!text_of(&effects).contains(off));
    Ok(())
}

fn group_text(id: i64, from: i64, username: &str, text: &str, entities: Value) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},
        "from":{"id":from,"first_name":"Someone","username":username},
        "text":text,"entities":entities}}))
    .unwrap()
}
fn mention_at(offset: usize, length: usize) -> Value {
    json!([{"type":"mention","offset":offset,"length":length}])
}
async fn card_jobs(e: &Engine) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM jobs WHERE tenant=? AND id LIKE '%:card:%' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str::<Value>(b).unwrap()["body"]["_card"].clone())
        .collect())
}

#[tokio::test]
async fn warn_and_ban_by_mention_act_like_replies_and_never_make_a_card() -> Result<()> {
    let (e, _) = setup().await?;
    // Cards on, the administrator on 名片呼叫名單 (1.1), so any stray card
    // would show up as a job.
    e.db.put_settings(
        &e.scope(CHAT),
        "card",
        &json!({"enabled":true,"trigger_users":[ADMIN],"cooldown":1,"listed_only":false}),
    )
    .await?;
    // The member has posted once, so their @username is known.
    e.handle(&group_text(1, MEMBER, "member_one", "hi", json!([])), AT)
        .await?;
    // 警告 @username, then again with a reason after the mention.
    let effects = e
        .handle(
            &group_text(2, ADMIN, "", "警告 @member_one", mention_at(3, 11)),
            AT,
        )
        .await?;
    assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    let effects = e
        .handle(
            &group_text(3, ADMIN, "", "警告  @member_one 发广告", mention_at(4, 11)),
            AT,
        )
        .await?;
    assert!(text_of(&effects).contains("(2/3)"));
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 2);
    // 封 + a mention of someone without a username (a text mention).
    let effects = e
        .handle(
            &group_text(
                4,
                ADMIN,
                "",
                "封 某人",
                json!([{"type":"text_mention","offset":2,"length":2,"user":{"id":43,"is_bot":false,"first_name":"某人"}}]),
            ),
            AT,
        )
        .await?;
    assert_eq!(bans(&effects), vec![43]);
    // Sent as a reply to one member, `封 @other` bans the other one.
    let mut reply_to_member = serde_json::to_value(reply(5, ADMIN, "封 某人", MEMBER))?;
    reply_to_member["message"]["entities"] = json!([{"type":"text_mention","offset":2,"length":2,"user":{"id":44,"is_bot":false,"first_name":"某人"}}]);
    let effects = e
        .handle(&serde_json::from_value(reply_to_member)?, AT)
        .await?;
    assert_eq!(bans(&effects), vec![44]);
    // An unknown @username is explained briefly.
    let effects = e
        .handle(
            &group_text(6, ADMIN, "", "警告 @nobody_here", mention_at(3, 12)),
            AT,
        )
        .await?;
    assert!(text_of(&effects).contains("找不到 @nobody_here"));
    assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
    // A member typing it is just chatting: no warning, and no card.
    let effects = e
        .handle(
            &group_text(7, 45, "", "警告 @member_one", mention_at(3, 11)),
            AT,
        )
        .await?;
    assert!(bans(&effects).is_empty() && !text_of(&effects).contains("警告 ("));
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 2);
    // Switched off: nothing happens, and still no card.
    e.db.put_settings(&e.scope(CHAT), "warn", &WarnSettings::default())
        .await?;
    let effects = e
        .handle(
            &group_text(8, ADMIN, "", "封 @member_one", mention_at(2, 11)),
            AT,
        )
        .await?;
    assert!(bans(&effects).is_empty());
    assert!(
        card_jobs(&e).await?.is_empty(),
        "no card for these combinations"
    );
    // Other words before a mention still make a card (封面 is not 封), and an
    // emoji before the @ no longer breaks the name (UTF-16 offsets).
    e.handle(
        &group_text(9, ADMIN, "", "封面 @member_one", mention_at(3, 11)),
        AT + 5,
    )
    .await?;
    e.handle(
        &group_text(10, ADMIN, "", "🎉 @member_one", mention_at(3, 11)),
        AT + 10,
    )
    .await?;
    let cards = card_jobs(&e).await?;
    assert_eq!(cards.len(), 2, "{cards:?}");
    assert!(cards.iter().all(|c| c["user"] == MEMBER));
    Ok(())
}

// ---- 處置修正 (09-28): warnings lapse after `warn.expire_days` ----------------

const DAY: i64 = 86_400;
async fn warn_settings(e: &Engine, expire_days: i64) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            expire_days,
            ..Default::default()
        },
    )
    .await
}

#[tokio::test]
async fn warnings_expire_after_the_configured_days() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    warn_settings(&e, 7).await?;
    let first = e.handle(&reply(1, ADMIN, "警告", MEMBER), AT).await?;
    assert!(text_of(&first).contains("(1/3)"));
    let second = e
        .handle(&reply(2, ADMIN, "警告", MEMBER), AT + 2 * DAY)
        .await?;
    assert!(text_of(&second).contains("(2/3)"));
    // Day 8: the first warning is more than 7 days old and no longer counts,
    // so the notice says 2, not 3, and nobody is banned.
    let third = e
        .handle(&reply(3, ADMIN, "警告", MEMBER), AT + 8 * DAY)
        .await?;
    let text = text_of(&third);
    assert!(text.contains("(2/3)") && !text.contains("已封禁"), "{text}");
    assert!(bans(&third).is_empty());
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 8 * DAY).await?,
        2
    );
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 100 * DAY).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn zero_days_never_expire_and_a_shorter_lifetime_applies_at_once() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    warn_settings(&e, 0).await?;
    e.handle(&reply(1, ADMIN, "警告", MEMBER), AT).await?;
    // 0 (chosen, no longer the default): a warning counts until the count is cleared.
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 400 * DAY).await?,
        1
    );
    // 30 days: the old warning stops counting at once; a recent one still counts.
    warn_settings(&e, 30).await?;
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 400 * DAY).await?,
        0
    );
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 10 * DAY).await?,
        1
    );
    // A new warning does not count the lapsed one, nor delete it: back at 0
    // (or any longer lifetime) it counts again, for every member alike.
    let effects = e
        .handle(&reply(2, ADMIN, "警告", MEMBER), AT + 400 * DAY)
        .await?;
    assert!(text_of(&effects).contains("(1/3)"));
    let kept: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(kept, 2);
    warn_settings(&e, 0).await?;
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 400 * DAY).await?,
        2
    );
    warn_settings(&e, 365).await?;
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 400 * DAY).await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn warnings_count_thirty_days_unless_the_group_chose_otherwise() -> Result<()> {
    // 09-28 使用者逐項核對: 30 days for new groups and for groups that never
    // set it; 0 still means forever.
    assert_eq!(WarnSettings::default().expire_days, 30);
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    // A group that saved its warn settings before the field existed.
    e.db.put_settings(
        &scope,
        "warn",
        &json!({"enabled":true,"warn_word":"警告","ban_word":"封","limit":3}),
    )
    .await?;
    let stored: WarnSettings = e.db.settings(&scope, "warn").await?;
    assert_eq!(stored.expire_days, 30);
    e.handle(&reply(1, ADMIN, "警告", MEMBER), AT).await?;
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 30 * DAY - 1).await?,
        1
    );
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 30 * DAY).await?,
        0
    );
    // A group that never saved any: the same 30 days.
    let fresh: WarnSettings = e.db.settings(&e.scope(-1002), "warn").await?;
    assert_eq!(fresh.expire_days, 30);
    // The page (反垃圾 → 更多) shows 30 days and marks 30 among 永久／7／30／90.
    let page = e
        .handle(&private_click(2, OWNER, &format!("m:{CHAT}:spam:more")), AT)
        .await?;
    let screen = page
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .map(|x| x.body.to_string())
        .unwrap_or_default();
    assert!(screen.contains("警告有效期: 30 天"), "{screen}");
    for days in [0, 7, 30, 90] {
        assert!(
            screen.contains(&format!("p:{CHAT}:warn:expire_days:{days}")),
            "{days}: {screen}"
        );
    }
    assert!(screen.contains("\"✅ 30\""), "{screen}");
    assert!(!screen.contains("\"✅ 永久\""), "{screen}");
    Ok(())
}

#[tokio::test]
async fn a_repeated_update_counts_one_warning() -> Result<()> {
    let (e, _) = setup().await?;
    let update = reply(1, ADMIN, "警告", MEMBER);
    for _ in 0..2 {
        let effects = e.handle(&update, AT).await?;
        assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    }
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 1);
    // Another message counts again.
    let effects = e.handle(&reply(2, ADMIN, "警告", MEMBER), AT).await?;
    assert!(text_of(&effects).contains("(2/3)"));
    Ok(())
}

#[tokio::test]
async fn automatic_warnings_share_the_lifetime() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    e.db.put_settings(
        &scope,
        "spam",
        &json!({"enabled":true,"contacts":true,"penalty":"warn","warn_limit":2,"warn_action":"mute","mute_seconds":3600}),
    )
    .await?;
    warn_settings(&e, 1).await?;
    let contact = |id: i64| -> Update {
        serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"M"},
            "contact":{"phone_number":"1","first_name":"X"}}}))
        .unwrap()
    };
    let first = e.handle(&contact(1), AT).await?;
    assert!(text_of(&first).contains("(1/2)"), "{first:?}");
    // Two days on, the first warning has lapsed: still one of two, no mute.
    let later = e.handle(&contact(2), AT + 2 * DAY).await?;
    assert!(text_of(&later).contains("(1/2)"), "{later:?}");
    assert!(later.iter().all(|x| x.method != "restrictChatMember"));
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 2 * DAY).await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn legacy_counts_carry_over() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    // A count from before 0021: one row per member, the last warning's time.
    sqlx::query(
        &e.db.sql(
            "INSERT INTO warnings (tenant,chat_id,user_id,count,updated_at) VALUES (?,?,?,?,?)",
        ),
    )
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(MEMBER)
    .bind(2_i64)
    .bind(AT)
    .execute(&e.db.pool)
    .await?;
    let carry = include_str!("../migrations/0021_moderation_fixes.sql")
        .split(';')
        .map(str::trim)
        .find(|statement| statement.starts_with("INSERT INTO warning_events"))
        .expect("the migration carries the counts over");
    // This bot's rows only: a shared test database keeps other runs' rows.
    sqlx::query(&format!("{carry} AND tenant='{}'", e.tenant))
        .execute(&e.db.pool)
        .await?;
    assert_eq!(warnings::count_at(&e, &scope, MEMBER, AT + 1).await?, 2);
    // They lapse together, from that last warning.
    warn_settings(&e, 1).await?;
    assert_eq!(
        warnings::count_at(&e, &scope, MEMBER, AT + 2 * DAY).await?,
        0
    );
    let effects = e
        .handle(&reply(1, ADMIN, "警告", MEMBER), AT + 2 * DAY)
        .await?;
    assert!(text_of(&effects).contains("(1/3)"));
    sqlx::query(&e.db.sql("DELETE FROM warnings WHERE tenant=?"))
        .bind(&e.tenant)
        .execute(&e.db.pool)
        .await?;
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R47) ------------------------------------------

#[tokio::test]
async fn warning_notices_read_as_the_reference_bot_and_quote_the_word() -> Result<()> {
    let (e, _) = setup().await?;
    // The replying administrator reads Simplified; the notice is the
    // group's, in the deployment's language (zh-TW in these tests), as the
    // rules' warnings are.
    e.db.save_user(
        &e.tenant,
        &serde_json::from_value(json!({"id":ADMIN,"first_name":"Actor"}))?,
    )
    .await?;
    e.db.set_preferences(&e.tenant, ADMIN, "zh-CN", "Asia/Shanghai")
        .await?;
    let who = "<a href=\"tg://user?id=42\">Ta&lt;rget</a>";
    for n in 1..=2 {
        let effects = e.handle(&reply(n, ADMIN, "警告", MEMBER), AT).await?;
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert_eq!(
            effects[0].body["text"],
            format!("⚠️ 用戶 {who} 已被警告 ({n}/3)。")
        );
        assert_eq!(effects[0].body["parse_mode"], "HTML");
        // Quoting the administrator's word.
        assert_eq!(effects[0].body["reply_parameters"]["message_id"], n);
        assert_eq!(
            effects[0].body["reply_parameters"]["allow_sending_without_reply"],
            true
        );
    }
    let effects = e.handle(&reply(3, ADMIN, "警告", MEMBER), AT).await?;
    assert_eq!(
        effects[0].body["text"],
        format!("⚠️ 用戶 {who} 已被警告 (3/3)，達到上限，已封禁。")
    );
    assert_eq!(effects[0].body["reply_parameters"]["message_id"], 3);
    assert_eq!(effects[1].method, "banChatMember");
    Ok(())
}

#[tokio::test]
async fn a_revoked_warning_is_told_in_the_deployments_language() -> Result<()> {
    // The count's notices are the group's: taking a warning back reads as
    // the warning did (zh-TW in these tests), whatever the administrator
    // reads.
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            revoke: true,
            ..Default::default()
        },
    )
    .await?;
    e.db.save_user(
        &e.tenant,
        &serde_json::from_value(json!({"id":ADMIN,"first_name":"Actor"}))?,
    )
    .await?;
    let who = "<a href=\"tg://user?id=42\">Ta&lt;rget</a>";
    for (n, language) in [(1, "en"), (4, "zh-CN")] {
        e.db.set_preferences(&e.tenant, ADMIN, language, "Asia/Shanghai")
            .await?;
        let warned = e.handle(&reply(n, ADMIN, "警告", MEMBER), AT).await?;
        assert_eq!(
            text_of(&warned),
            format!("⚠️ 用戶 {who} 已被警告 (1/3)。"),
            "{language}"
        );
        let revoked = e
            .handle(&reply(n + 1, ADMIN, "撤销警告", MEMBER), AT)
            .await?;
        assert_eq!(
            text_of(&revoked),
            format!("已撤銷 {who} 的一次警告，目前 0/3。"),
            "{language}"
        );
        let none = e
            .handle(&reply(n + 2, ADMIN, "撤销警告", MEMBER), AT)
            .await?;
        assert_eq!(
            text_of(&none),
            format!("{who} 目前沒有警告。"),
            "{language}"
        );
    }
    Ok(())
}

// ---- 09-30: 警告 and 封 clean the group of the member's messages ----------

/// The message ids a batch of effects deletes, in order.
fn deleted(effects: &[Effect]) -> Vec<i64> {
    effects
        .iter()
        .filter(|e| e.method == "deleteMessages")
        .flat_map(|e| {
            e.body["message_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_i64().unwrap())
                .collect::<Vec<_>>()
        })
        .collect()
}
async fn seen(e: &Engine, user: i64, message: i64, sent_at: i64) -> Result<()> {
    sqlx::query(&e.db.sql(
        "INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(user)
    .bind(message)
    .bind(sent_at)
    .execute(&e.db.pool)
    .await?;
    Ok(())
}

#[tokio::test]
async fn warn_and_ban_delete_the_members_recent_messages() -> Result<()> {
    let (e, api) = setup().await?;
    // The member's messages: two within the day, one three days old; and
    // another member's message.
    for (user, message, sent_at) in [
        (MEMBER, 50, AT - 60),
        (MEMBER, 51, AT - 30),
        (MEMBER, 20, AT - 3 * 86_400),
        (43, 52, AT - 10),
    ] {
        seen(&e, user, message, sent_at).await?;
    }
    // 警告: the warning, and every recent message of theirs goes.
    let effects = e.handle(&reply(100, ADMIN, "警告", MEMBER), AT).await?;
    assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    assert_eq!(deleted(&effects), vec![50, 51]);
    // More than a hundred: a hundred to a request.
    for n in 0..150 {
        seen(&e, 44, 1000 + n, AT - 100).await?;
    }
    let effects = e.handle(&reply(101, ADMIN, "封", 44), AT).await?;
    assert_eq!(bans(&effects), vec![44]);
    let requests: Vec<usize> = effects
        .iter()
        .filter(|x| x.method == "deleteMessages")
        .map(|x| x.body["message_ids"].as_array().unwrap().len())
        .collect();
    assert_eq!(requests, [100, 50]);
    // 撤销警告 and 解 delete nothing.
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            revoke: true,
            ..Default::default()
        },
    )
    .await?;
    for (id, word) in [(102, "撤销警告"), (103, "解")] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert!(deleted(&effects).is_empty(), "{word}: {effects:?}");
    }
    // Without the right to delete, the bot still warns and deletes nothing.
    api.members.lock().unwrap().insert(
        99,
        json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":false,"user":{"id":99}}),
    );
    let effects = e.handle(&reply(104, ADMIN, "警告", 43), AT).await?;
    assert!(text_of(&effects).contains("(1/3)"), "{effects:?}");
    assert!(deleted(&effects).is_empty(), "{effects:?}");
    Ok(())
}

// ---- 09-30: 禁N, and the notices of a moderator's action fade -----------

/// The `until_date` of each mute a batch of effects makes.
fn mutes(effects: &[Effect]) -> Vec<i64> {
    effects
        .iter()
        .filter(|e| {
            e.method == "restrictChatMember" && e.body["permissions"]["can_send_messages"] == false
        })
        .map(|e| e.body["until_date"].as_i64().unwrap())
        .collect()
}
/// How long after it is sent each notice deletes itself (`None`: it stays).
fn fades(effects: &[Effect]) -> Vec<Option<i64>> {
    effects
        .iter()
        .filter(|e| e.method == "sendMessage")
        .map(|e| e.body["_after_send"]["delete_after"].as_i64())
        .collect()
}
fn command(id: i64, from: i64, text: &str) -> Update {
    let length = text.split_whitespace().next().unwrap_or("").chars().count();
    group_text(
        id,
        from,
        "",
        text,
        json!([{"type":"bot_command","offset":0,"length":length}]),
    )
}

#[tokio::test]
async fn mute_word_and_minutes_mutes_the_member_replied_to() -> Result<()> {
    let (e, _) = setup().await?;
    // 禁100: a hundred minutes, and the group is told for how long.
    let effects = e.handle(&reply(1, ADMIN, "禁100", MEMBER), AT).await?;
    assert_eq!(mutes(&effects), vec![AT + 6000], "{effects:?}");
    let text = text_of(&effects);
    assert!(
        text.contains("100 分") && text.contains("Ta&lt;rget"),
        "{text}"
    );
    // A space between, or full-width digits: the same word.
    for (id, word, until) in [(2, "禁 5", AT + 300), (3, "禁１０", AT + 600)] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert_eq!(mutes(&effects), vec![until], "{word}: {effects:?}");
    }
    // The word alone or with other text, or not a reply: ordinary chat.
    for (id, word) in [(4, "禁"), (5, "禁言"), (6, "禁100分钟")] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert!(mutes(&effects).is_empty(), "{word}: {effects:?}");
    }
    let effects = e
        .handle(&group_text(7, ADMIN, "", "禁100", json!([])), AT)
        .await?;
    assert!(mutes(&effects).is_empty(), "{effects:?}");
    // Nought, or more than a year: told briefly, nobody muted.
    for (id, word) in [(8, "禁0"), (9, "禁525601"), (10, "禁99999999999999999999")] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert!(mutes(&effects).is_empty(), "{word}: {effects:?}");
        assert!(text_of(&effects).contains("525600"), "{word}: {effects:?}");
        assert_eq!(effects[0].body["_after_send"]["delete_after"], 15);
    }
    // A member typing it is chatting; one on the moderator list mutes.
    let effects = e.handle(&reply(11, 43, "禁100", MEMBER), AT).await?;
    assert!(mutes(&effects).is_empty(), "{effects:?}");
    gouer::moderation::moderators::add(&e.db, &e.scope(CHAT), 43, OWNER, AT).await?;
    let effects = e.handle(&reply(12, 43, "禁100", MEMBER), AT).await?;
    assert_eq!(mutes(&effects), vec![AT + 6000], "{effects:?}");
    // The group's own word, in either script; and reply moderation off.
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            mute_word: "闭嘴".into(),
            ..Default::default()
        },
    )
    .await?;
    for (id, word, until) in [(13, "闭嘴30", AT + 1800), (14, "閉嘴 1", AT + 60)] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert_eq!(mutes(&effects), vec![until], "{word}: {effects:?}");
    }
    let effects = e.handle(&reply(15, ADMIN, "禁30", MEMBER), AT).await?;
    assert!(mutes(&effects).is_empty(), "{effects:?}");
    e.db.put_settings(&e.scope(CHAT), "warn", &WarnSettings::default())
        .await?;
    let effects = e.handle(&reply(16, ADMIN, "禁30", MEMBER), AT).await?;
    assert!(mutes(&effects).is_empty(), "{effects:?}");
    Ok(())
}

#[tokio::test]
async fn moderation_notices_delete_themselves_after_the_groups_time() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            revoke: true,
            ..Default::default()
        },
    )
    .await?;
    // Five minutes unless the group chose otherwise: each reply word's
    // notice ...
    for (id, word) in [
        (1, "警告"),
        (2, "撤销警告"),
        (3, "禁100"),
        (4, "解"),
        (5, "封"),
    ] {
        let effects = e.handle(&reply(id, ADMIN, word, MEMBER), AT).await?;
        assert_eq!(fades(&effects), vec![Some(300)], "{word}: {effects:?}");
    }
    // ... the warning that reaches the limit and bans ...
    for id in 6..=7 {
        e.handle(&reply(id, ADMIN, "警告", 43), AT).await?;
    }
    let effects = e.handle(&reply(8, ADMIN, "警告", 43), AT).await?;
    assert_eq!(bans(&effects), vec![43]);
    assert_eq!(fades(&effects), vec![Some(300)], "{effects:?}");
    // ... and a command's result.
    for (id, text) in [(9, "/mute 44 10"), (10, "/ban 44"), (11, "/unban 44")] {
        let effects = e.handle(&command(id, ADMIN, text), AT).await?;
        assert_eq!(fades(&effects), vec![Some(300)], "{text}: {effects:?}");
    }
    // 0 keeps them.
    e.db.put_settings(
        &e.scope(CHAT),
        "warn",
        &WarnSettings {
            enabled: true,
            notice_after: 0,
            ..Default::default()
        },
    )
    .await?;
    let effects = e.handle(&reply(12, ADMIN, "警告", 45), AT).await?;
    assert_eq!(fades(&effects), vec![None], "{effects:?}");
    let effects = e.handle(&command(13, ADMIN, "/mute 45 10"), AT).await?;
    assert_eq!(fades(&effects), vec![None], "{effects:?}");
    Ok(())
}

/// The owner typing in their private chat (an open input takes it).
fn private_typed(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":OWNER,"type":"private"},"from":{"id":OWNER,"is_bot":false,"first_name":"Owner"},
        "text":text}}))
    .unwrap()
}
async fn more_page(e: &Engine, id: i64) -> Result<String> {
    let page = e
        .handle(
            &private_click(id, OWNER, &format!("m:{CHAT}:spam:more")),
            AT,
        )
        .await?;
    Ok(page
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .map(|x| x.body.to_string())
        .unwrap_or_default())
}

#[tokio::test]
async fn the_page_sets_the_mute_word_and_how_long_notices_stay() -> Result<()> {
    let (e, _) = setup().await?;
    let screen = more_page(&e, 1).await?;
    assert!(screen.contains("「禁100」"), "{screen}");
    assert!(screen.contains(": 5分"), "{screen}");
    for seconds in [0, 60, 300, 600] {
        assert!(
            screen.contains(&format!("p:{CHAT}:warn:notice_after:{seconds}")),
            "{seconds}: {screen}"
        );
    }
    for field in ["notice_after", "mute_word"] {
        assert!(
            screen.contains(&format!("f:{CHAT}:warn:{field}")),
            "{field}: {screen}"
        );
    }
    // ✏️ takes a time such as 3分.
    e.handle(
        &private_click(2, OWNER, &format!("f:{CHAT}:warn:notice_after")),
        AT,
    )
    .await?;
    e.handle(&private_typed(3, "3分"), AT).await?;
    let stored: WarnSettings = e.db.settings(&e.scope(CHAT), "warn").await?;
    assert_eq!(stored.notice_after, 180);
    let effects = e.handle(&reply(4, ADMIN, "警告", MEMBER), AT).await?;
    assert_eq!(fades(&effects), vec![Some(180)], "{effects:?}");
    // 「-」 turns 禁N off, and the page says so.
    e.handle(
        &private_click(5, OWNER, &format!("f:{CHAT}:warn:mute_word")),
        AT,
    )
    .await?;
    e.handle(&private_typed(6, "-"), AT).await?;
    let stored: WarnSettings = e.db.settings(&e.scope(CHAT), "warn").await?;
    assert_eq!(stored.mute_word, "");
    assert!(more_page(&e, 7).await?.contains("禁N 已停用"));
    let effects = e.handle(&reply(8, ADMIN, "禁100", MEMBER), AT).await?;
    assert!(mutes(&effects).is_empty(), "{effects:?}");
    // Another word's word is refused.
    e.handle(
        &private_click(9, OWNER, &format!("f:{CHAT}:warn:mute_word")),
        AT,
    )
    .await?;
    let _ = e.handle(&private_typed(10, "解"), AT).await;
    let stored: WarnSettings = e.db.settings(&e.scope(CHAT), "warn").await?;
    assert_eq!(stored.mute_word, "");
    Ok(())
}
