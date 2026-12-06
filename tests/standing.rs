//! 人群權限分組 (10-10; Docs/design/人群權限分組-模型-20261010.md): who may
//! operate the bot comes from its owners alone. An owner operates it in
//! every group it serves; the people on the bot's 授權名單 in the groups an
//! owner created, and in any other once that group made them an
//! administrator; a group's own creator operates it there as the 授權名單
//! does (11-11, 「每個人都可以是自己的群主，但是業主比群主更高一階」), its
//! other administrators are nobody to the bot. On a clone the owner is its buyer. 原委者 has the advertising
//! of every bot and nothing else; an engineer everything.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        operators,
        standing::{self, Standing},
    },
    db::Database,
    model::{Effect, Update},
    moderation::{moderators, rules},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// The bot's owner (GOUER_OWNER_USERS), 原委者 (GOUER_PRINCIPAL_USERS) and
/// the engineer (GOUER_ENGINEER_USERS) of this test binary: three people.
const OWNER: i64 = 1;
const PRINCIPAL: i64 = 2;
const ENGINEER: i64 = 3;
/// HOME and SECOND are the owner's own groups; ELSEWHERE is HOST's, where
/// the owner is nobody to the platform; the bot is out of AWAY.
const HOME: i64 = -1001;
const ELSEWHERE: i64 = -1002;
const AWAY: i64 = -1003;
const SECOND: i64 = -1004;
/// STAFF is on the bot's 授權名單: a member of HOME and of ELSEWHERE, not in
/// SECOND. MEMBER and STRANGER are on no list; HOST created ELSEWHERE and
/// LOCAL administers it.
const STAFF: i64 = 7;
const LOCAL: i64 = 8;
const STRANGER: i64 = 11;
const MEMBER: i64 = 12;
const HOST: i64 = 50;
/// Who bought the clone of `clone`.
const BUYER: i64 = 60;

fn people() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe {
        std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string());
        std::env::set_var("GOUER_PRINCIPAL_USERS", PRINCIPAL.to_string());
        std::env::set_var("GOUER_ENGINEER_USERS", ENGINEER.to_string());
    });
}

/// Member records by (chat, user) as the platform has them. Anyone not named
/// has left; `"out"` stands for a group the bot is no longer in, which the
/// platform refuses to answer for.
#[derive(Default)]
struct Groups {
    members: Mutex<HashMap<(i64, i64), &'static str>>,
    sent: Mutex<Vec<(String, Value)>>,
}
impl Groups {
    fn set(&self, chat: i64, user: i64, status: &'static str) {
        self.members.lock().unwrap().insert((chat, user), status);
    }
    fn record(user: i64, status: &str) -> Value {
        match status {
            // The bot administers with what it needs.
            "bot" | "administrator" => json!({"status":"administrator","user":{"id":user},
                "can_restrict_members":true,"can_delete_messages":true,
                "can_pin_messages":true,"can_invite_users":true}),
            status => json!({"status":status,"user":{"id":user}}),
        }
    }
}
#[async_trait]
impl BotApi for Groups {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.sent
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let refused = || ApiError::Rejected {
            code: 403,
            retry_after: None,
        };
        Ok(match method {
            "getChatMember" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let user = body["user_id"].as_i64().unwrap();
                match self.members.lock().unwrap().get(&(chat, user)).copied() {
                    Some("out") => return Err(refused()),
                    status => Self::record(user, status.unwrap_or("left")),
                }
            }
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"Group",
                "permissions":{"can_send_messages":true}}),
            "getChatAdministrators" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let members = self.members.lock().unwrap();
                if members.iter().any(|((c, _), s)| *c == chat && *s == "out") {
                    return Err(refused());
                }
                let mut admins: Vec<(i64, &str)> = members
                    .iter()
                    .filter(|((c, _), s)| {
                        *c == chat && matches!(**s, "creator" | "administrator" | "bot")
                    })
                    .map(|((_, user), status)| (*user, *status))
                    .collect();
                admins.sort();
                Value::Array(admins.iter().map(|(u, s)| Self::record(*u, s)).collect())
            }
            "getChatMemberCount" => json!(3),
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

async fn setup() -> Result<(Engine, Arc<Groups>)> {
    people();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let groups = Arc::new(Groups::default());
    for (chat, user, status) in [
        (HOME, OWNER, "creator"),
        (HOME, STAFF, "member"),
        (HOME, MEMBER, "member"),
        (HOME, BOT, "bot"),
        (SECOND, OWNER, "creator"),
        (SECOND, BOT, "bot"),
        (ELSEWHERE, HOST, "creator"),
        (ELSEWHERE, LOCAL, "administrator"),
        (ELSEWHERE, STAFF, "member"),
        (ELSEWHERE, MEMBER, "member"),
        (ELSEWHERE, BOT, "bot"),
        (AWAY, OWNER, "out"),
        (AWAY, STAFF, "out"),
    ] {
        groups.set(chat, user, status);
    }
    let e = Engine {
        db,
        api: groups.clone(),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    operators::add(&e.db, &e.tenant, STAFF, OWNER, AT).await?;
    for chat in [HOME, SECOND, ELSEWHERE] {
        e.bind(chat, OWNER).await?;
    }
    for (id, user) in [(1, OWNER), (2, STAFF), (3, PRINCIPAL), (4, ENGINEER)] {
        e.handle(&private(id, user, "/start"), AT).await?;
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    Ok((e, groups))
}
/// A clone of the deployment's bot, bought by BUYER, on the same platform.
async fn clone_of(main: &Engine) -> Result<Engine> {
    let clone = Engine {
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        lookups: Arc::default(),
        ..main.clone()
    };
    sqlx::query(&clone.db.sql(
        "INSERT INTO child_bots (id,owner_id,token_ciphertext,database_ciphertext,state,created_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(&clone.tenant)
    .bind(BUYER)
    .bind("sealed")
    .bind("")
    .bind("active")
    .bind(AT)
    .execute(&clone.db.pool)
    .await?;
    Ok(clone)
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":format!("U{from}")},"text":text}})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":from,"first_name":format!("U{from}")},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
}
/// `actor` says `text` in `chat`, in reply to a message of `to`.
fn replying(text: &str, actor: i64, chat: i64, to: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "from":{"id":actor,"first_name":format!("U{actor}")},"chat":{"id":chat,"type":"supergroup"},"text":text,
        "reply_to_message":{"message_id":id - 1,"date":AT,"chat":{"id":chat,"type":"supergroup"},
        "from":{"id":to,"is_bot":false,"first_name":format!("U{to}")},"text":"hi"}}}))
    .unwrap()
}
/// `by` makes the bot an administrator of `chat`.
fn promoted(id: i64, chat: i64, by: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"my_chat_member":{
        "chat":{"id":chat,"type":"supergroup","title":"Group"},
        "from":{"id":by,"first_name":format!("U{by}")},"date":AT,
        "old_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":"member"},
        "new_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":"administrator"}}}))
    .unwrap()
}
fn page(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("a page")
}
fn text(effects: &[Effect]) -> String {
    page(effects).body["text"].as_str().unwrap().to_owned()
}
/// Everything said by the effects, pages or not.
fn said(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn callbacks(effects: &[Effect]) -> Vec<String> {
    page(effects).body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().clone())
        .filter_map(|b| b["callback_data"].as_str().map(str::to_owned))
        .collect()
}
fn refused(result: &Result<Vec<Effect>>, part: &str) -> bool {
    result
        .as_ref()
        .is_err_and(|error| error.to_string().contains(part))
}
async fn whitelist(e: &Engine, chat: i64) -> Result<Vec<i64>> {
    let cleanup: rules::CleanupSettings = e.db.settings(&e.scope(chat), "cleanup").await?;
    Ok(cleanup.whitelist)
}
async fn bound(e: &Engine, chat: i64) -> Result<bool> {
    let active: Option<i64> = sqlx::query_scalar(
        &e.db
            .sql("SELECT active FROM chats WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(chat)
    .fetch_optional(&e.db.pool)
    .await?;
    Ok(active == Some(1))
}

/// 第一組: an owner operates the bot in every group it serves, whoever
/// created the group and whether they are in it or not, the lists and the
/// whitelist included. The group's own creator operates it there a step
/// below them (11-11); its other administrators are nobody to the bot.
#[tokio::test]
async fn an_owner_operates_every_group_and_its_creator_a_step_below() -> Result<()> {
    let (e, _) = setup().await?;
    for chat in [HOME, SECOND, ELSEWHERE] {
        assert_eq!(e.standing(chat, OWNER, None).await?, Some(Standing::Owner));
        assert_eq!(
            e.standing(chat, OWNER, Some(AT)).await?,
            Some(Standing::Owner)
        );
        assert!(e.authorized(chat, OWNER, AT).await?);
        e.require_manage(chat, OWNER).await?;
        e.require_manage_view(chat, OWNER, AT).await?;
        moderators::require_owner(&e, chat, OWNER).await?;
    }
    operators::require_owner(&e, OWNER).await?;
    // Binding records the group's real creator: stored IDs are no authority.
    let recorded: (i64, i64) = sqlx::query_as(
        &e.db
            .sql("SELECT owner_id,active FROM chats WHERE tenant=? AND chat_id=?"),
    )
    .bind(&e.tenant)
    .bind(ELSEWHERE)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(recorded, (HOST, 1));
    // 加白 is whoever operates the bot's: the owner's in HOST's group too.
    e.handle(&replying("加白", OWNER, ELSEWHERE, MEMBER, 32), AT)
        .await?;
    assert_eq!(whitelist(&e, ELSEWHERE).await?, [MEMBER]);
    e.handle(&replying("移白", OWNER, ELSEWHERE, MEMBER, 34), AT)
        .await?;
    assert!(whitelist(&e, ELSEWHERE).await?.is_empty());

    // HOST created ELSEWHERE: they operate the bot there as the 授權名單
    // does (11-11), by word, by command or by panel, and bind it; the
    // owners' own stays the owners'. Nowhere else.
    assert_eq!(
        e.standing(ELSEWHERE, HOST, None).await?,
        Some(Standing::Manager)
    );
    assert_eq!(
        e.standing(ELSEWHERE, HOST, Some(AT)).await?,
        Some(Standing::Manager)
    );
    assert!(e.authorized(ELSEWHERE, HOST, AT).await?);
    e.require_manage(ELSEWHERE, HOST).await?;
    e.require_manage_view(ELSEWHERE, HOST, AT).await?;
    moderators::require_owner(&e, ELSEWHERE, HOST).await?;
    e.bind(ELSEWHERE, HOST).await?;
    assert!(operators::require_owner(&e, HOST).await.is_err());
    for chat in [HOME, SECOND] {
        assert_eq!(e.standing(chat, HOST, None).await?, None);
    }
    // LOCAL administers ELSEWHERE without having created it: nothing there
    // (「外人群主一率不允許操作」 holds for the administrators they make).
    assert_eq!(e.standing(ELSEWHERE, LOCAL, None).await?, None);
    assert!(!e.authorized(ELSEWHERE, LOCAL, AT).await?);
    let refusal = e.require_manage(ELSEWHERE, LOCAL).await.unwrap_err();
    assert_eq!(
        refusal.to_string(),
        "只有業主和業主授權的人可以操作機器人。"
    );
    assert!(e.require_manage_view(ELSEWHERE, LOCAL, AT).await.is_err());
    assert!(
        moderators::require_owner(&e, ELSEWHERE, LOCAL)
            .await
            .is_err()
    );
    assert!(e.bind(ELSEWHERE, LOCAL).await.is_err());
    // The creator's 加白 is done; an administrator's is answered, and
    // changes nothing.
    e.handle(&replying("加白", HOST, ELSEWHERE, MEMBER, 35), AT)
        .await?;
    assert_eq!(whitelist(&e, ELSEWHERE).await?, [MEMBER]);
    e.handle(&replying("移白", HOST, ELSEWHERE, MEMBER, 37), AT)
        .await?;
    assert!(whitelist(&e, ELSEWHERE).await?.is_empty());
    let answer = e
        .handle(&replying("加白", LOCAL, ELSEWHERE, MEMBER, 36), AT)
        .await?;
    assert!(said(&answer).contains("你沒有業主的授權"), "{answer:?}");
    assert!(whitelist(&e, ELSEWHERE).await?.is_empty());
    // A member's is ordinary chat.
    let nothing = e
        .handle(&replying("加白", MEMBER, ELSEWHERE, STRANGER, 38), AT)
        .await?;
    assert!(!said(&nothing).contains("授權"), "{nothing:?}");
    assert!(whitelist(&e, ELSEWHERE).await?.is_empty());
    Ok(())
}

/// 第二組 and 第四組: someone on the bot's 授權名單 operates it in every
/// group an owner created, an administrator there or not, a member or not;
/// in a group somebody else created only once that group made them an
/// administrator. They change a group's own lists, never the bot's; off
/// the list they operate nothing anywhere, at once.
#[tokio::test]
async fn the_listed_operate_the_owners_groups_and_others_as_administrators() -> Result<()> {
    let (e, groups) = setup().await?;
    // In the owner's groups: HOME, where STAFF is a member, and SECOND,
    // where STAFF is not: the list is one for the whole bot.
    for chat in [HOME, SECOND] {
        assert_eq!(
            e.standing(chat, STAFF, None).await?,
            Some(Standing::Manager)
        );
        assert!(e.authorized(chat, STAFF, AT).await?);
        e.require_manage(chat, STAFF).await?;
        e.require_manage_view(chat, STAFF, AT).await?;
        moderators::require_owner(&e, chat, STAFF).await?;
    }
    // The whitelist is theirs to change there (the creator's alone before).
    e.handle(&replying("加白", STAFF, HOME, MEMBER, 40), AT)
        .await?;
    assert_eq!(whitelist(&e, HOME).await?, [MEMBER]);
    // The bot's own list is the owners': not on the page, not in a group.
    assert!(operators::require_owner(&e, STAFF).await.is_err());
    let asked = e.handle(&private(41, STAFF, "/admins"), AT).await;
    assert!(refused(&asked, "只限業主"), "{asked:?}");
    let told = e
        .handle(&replying("/addadmin", STAFF, HOME, MEMBER, 43), AT)
        .await?;
    assert!(said(&told).contains("只有業主可以增刪授權名單"), "{told:?}");
    assert!(!operators::listed(&e.db, &e.tenant, MEMBER).await?);

    // In HOST's group a member is nobody, listed or not…
    assert_eq!(e.standing(ELSEWHERE, STAFF, None).await?, None);
    assert!(!e.authorized(ELSEWHERE, STAFF, AT).await?);
    assert!(e.require_manage(ELSEWHERE, STAFF).await.is_err());
    // …until HOST makes them an administrator: the group's own consent.
    groups.set(ELSEWHERE, STAFF, "administrator");
    assert_eq!(
        e.standing(ELSEWHERE, STAFF, None).await?,
        Some(Standing::Manager)
    );
    e.require_manage(ELSEWHERE, STAFF).await?;
    moderators::require_owner(&e, ELSEWHERE, STAFF).await?;
    e.bind(ELSEWHERE, STAFF).await?;
    // Taken back, it ends there, and only there.
    groups.set(ELSEWHERE, STAFF, "member");
    assert_eq!(e.standing(ELSEWHERE, STAFF, None).await?, None);
    assert_eq!(
        e.standing(HOME, STAFF, None).await?,
        Some(Standing::Manager)
    );
    // A group the bot is out of is nobody's but the owners'.
    assert_eq!(e.standing(AWAY, STAFF, None).await?, None);

    // The people of HOST's group are no more for administering it.
    assert_eq!(e.standing(HOME, LOCAL, None).await?, None);
    assert_eq!(e.standing(HOME, MEMBER, None).await?, None);

    // Off the list: nothing, anywhere, at once, whatever a view remembered.
    groups.set(ELSEWHERE, STAFF, "administrator");
    // (The member update the platform sends retires the cached record.)
    e.lookups.forget(ELSEWHERE, STAFF);
    assert!(e.authorized(ELSEWHERE, STAFF, AT).await?);
    operators::remove(&e.db, &e.tenant, STAFF).await?;
    for chat in [HOME, SECOND, ELSEWHERE] {
        assert_eq!(e.standing(chat, STAFF, None).await?, None, "{chat}");
        assert!(!e.authorized(chat, STAFF, AT).await?, "{chat}");
        assert!(e.require_manage(chat, STAFF).await.is_err(), "{chat}");
    }
    Ok(())
}

/// `/addadmin` and `/deladmin` in a group are the owner's way onto and off
/// the bot's list, and say what is left for the owner to do by hand: the
/// rules spare administrators only, and the bot makes nobody one.
#[tokio::test]
async fn an_owner_lists_people_from_a_group_and_is_told_what_is_left() -> Result<()> {
    let (e, groups) = setup().await?;
    let added = e
        .handle(&replying("/addadmin", OWNER, HOME, MEMBER, 50), AT)
        .await?;
    let line = said(&added);
    assert!(line.contains("加入授權名單"), "{line}");
    assert!(line.contains("他在本群還不是管理員"), "{line}");
    assert!(operators::listed(&e.db, &e.tenant, MEMBER).await?);
    // Listed for the whole bot: in the owner's other group too.
    assert_eq!(
        e.standing(SECOND, MEMBER, None).await?,
        Some(Standing::Manager)
    );
    let record: (i64, String) = sqlx::query_as(&e.db.sql(
        "SELECT chat_id,body FROM audit_log WHERE tenant=? AND action='operators_changed' ORDER BY created_at DESC",
    ))
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(record.0, 0, "the bot's own list is recorded under chat 0");
    assert!(record.1.contains(&MEMBER.to_string()), "{}", record.1);
    // Again: said, nothing more.
    let again = e
        .handle(&replying("/addadmin", OWNER, HOME, MEMBER, 52), AT)
        .await?;
    assert!(said(&again).contains("已經在授權名單裡"), "{again:?}");
    // An administrator already: nothing is left to do.
    groups.set(HOME, STRANGER, "administrator");
    let ready = e
        .handle(&replying("/addadmin", OWNER, HOME, STRANGER, 54), AT)
        .await?;
    assert!(!said(&ready).contains("還不是管理員"), "{ready:?}");
    // Off the list: at once everywhere, and the platform's rank is not
    // taken with it.
    let gone = e
        .handle(&replying("/deladmin", OWNER, HOME, STRANGER, 56), AT)
        .await?;
    let line = said(&gone);
    assert!(line.contains("移出授權名單"), "{line}");
    assert!(line.contains("管理員身份不會跟著取消"), "{line}");
    assert_eq!(e.standing(HOME, STRANGER, None).await?, None);
    // Not themself; not a member's to do, who gets no answer at all.
    let own = e
        .handle(&replying("/addadmin", OWNER, HOME, OWNER, 58), AT)
        .await?;
    assert!(said(&own).contains("業主本來就可以操作"), "{own:?}");
    // An administrator the owners gave nothing is refused as for any
    // management command; a member gets no answer at all.
    let refused = e
        .handle(&replying("/addadmin", LOCAL, ELSEWHERE, MEMBER, 60), AT)
        .await?;
    assert!(
        said(&refused).contains("你沒有權限使用這個指令"),
        "{refused:?}"
    );
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [STAFF, MEMBER]);
    Ok(())
}

/// `/admins`: the owners' page of the bot's list, and one page a listed
/// member saying where they administer and where that is still to do.
#[tokio::test]
async fn the_owners_page_keeps_the_list_and_says_where_each_administers() -> Result<()> {
    let (e, groups) = setup().await?;
    let shown = e.handle(&private(70, OWNER, "/admins"), AT).await?;
    let screen = text(&shown);
    for part in [
        "授權名單",
        "整台機器人只有這一份",
        "請到每個群手動把他設為 Telegram 管理員",
        "(1/100)",
        &STAFF.to_string(),
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    assert_eq!(
        callbacks(&shown),
        [
            format!("ops:0:who:{STAFF}"),
            "ops:0:set".to_owned(),
            "amn:0:new".to_owned(),
        ]
    );
    // STAFF administers ELSEWHERE alone: HOME and SECOND are the owner's,
    // where it is still to do; nothing is known of a group the bot left.
    groups.set(ELSEWHERE, STAFF, "administrator");
    let who = e
        .handle(&click(71, OWNER, &format!("ops:0:who:{STAFF}")), AT)
        .await?;
    let seen = text(&who);
    assert!(seen.contains("已是管理員</b>（1）"), "{seen}");
    assert!(seen.contains("業主的群，還不是管理員</b>（2）"), "{seen}");
    assert!(!seen.contains("別人建的群，還不是管理員"), "{seen}");
    groups.set(ELSEWHERE, STAFF, "member");
    groups.set(HOME, STAFF, "administrator");
    let who = e
        .handle(&click(72, OWNER, &format!("ops:0:who:{STAFF}")), AT)
        .await?;
    let seen = text(&who);
    assert!(seen.contains("已是管理員</b>（1）"), "{seen}");
    assert!(seen.contains("業主的群，還不是管理員</b>（1）"), "{seen}");
    assert!(seen.contains("別人建的群，還不是管理員</b>（1）"), "{seen}");
    assert_eq!(
        callbacks(&who),
        [format!("ops:0:rm:{STAFF}"), "ops:0".to_owned()]
    );
    // Typed lines add and remove; what is left to do is said.
    e.handle(&click(73, OWNER, "ops:0:set"), AT).await?;
    let edited = e
        .handle(&private(74, OWNER, &format!("{MEMBER}\n-{STAFF}")), AT)
        .await?;
    let notice = text(&edited);
    assert!(notice.contains("已加入 1 人、移出 1 人"), "{notice}");
    assert!(notice.contains("手動把新加入的人設為管理員"), "{notice}");
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [MEMBER]);
    let removed = e
        .handle(&click(75, OWNER, &format!("ops:0:rm:{MEMBER}")), AT)
        .await?;
    assert!(text(&removed).contains("已移出名單"), "{}", text(&removed));
    assert!(operators::list(&e.db, &e.tenant).await?.is_empty());

    // Someone listed reads the names from a group they operate the bot in,
    // and changes nothing; nobody else opens it.
    operators::add(&e.db, &e.tenant, STAFF, OWNER, AT).await?;
    let read = e
        .handle(&click(76, STAFF, &format!("ops:{HOME}")), AT)
        .await?;
    assert!(text(&read).contains("只有業主可以修改這份名單"));
    assert_eq!(callbacks(&read), [format!("perm:{HOME}")]);
    for forged in [
        format!("ops:{HOME}:set"),
        format!("ops:{HOME}:rm:{STAFF}"),
        format!("ops:{HOME}:who:{STAFF}"),
        "ops:0".to_owned(),
    ] {
        let tried = e.handle(&click(77, STAFF, &forged), AT).await;
        assert!(tried.is_err(), "{forged}: {tried:?}");
    }
    let stranger = e
        .handle(&click(78, STRANGER, &format!("ops:{HOME}")), AT)
        .await;
    assert!(stranger.is_err(), "{stranger:?}");
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [STAFF]);
    // A button of 跨群管理's page, kept from before 10-10, opens the list.
    let old = e.handle(&click(79, OWNER, "osd:onyes"), AT).await?;
    assert!(text(&old).contains("整台機器人只有這一份"));
    let forged = e.handle(&click(80, STAFF, "osd:onyes"), AT).await;
    assert!(forged.is_err(), "{forged:?}");
    Ok(())
}

/// The bot's list is started once from the lists its groups had: whoever
/// one of the owners listed in any group. What others listed is not the
/// owners' choice; someone the owners took off since is not put back.
#[tokio::test]
async fn the_list_is_started_once_from_what_the_owners_had_listed() -> Result<()> {
    let (e, _) = setup().await?;
    operators::remove(&e.db, &e.tenant, STAFF).await?;
    for (chat, user, by, at) in [
        (HOME, STAFF, OWNER, 20_i64),
        (SECOND, STAFF, OWNER, 30),
        (HOME, MEMBER, OWNER, 10),
        (ELSEWHERE, LOCAL, HOST, 5),
        (ELSEWHERE, STRANGER, STAFF, 6),
    ] {
        sqlx::query(&e.db.sql(
            "INSERT INTO operators (tenant,chat_id,user_id,added_by,created_at) VALUES (?,?,?,?,?)",
        ))
        .bind(&e.tenant)
        .bind(chat)
        .bind(user)
        .bind(by)
        .bind(at)
        .execute(&e.db.pool)
        .await?;
    }
    assert_eq!(operators::seed(&e.db, &e.tenant).await?, 2);
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [MEMBER, STAFF]);
    // The groups' own rows stay where they were.
    let kept: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM operators WHERE tenant=? AND chat_id<>0"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(kept, 5);
    // Once: whoever the owners take off afterwards stays off.
    operators::remove(&e.db, &e.tenant, MEMBER).await?;
    assert_eq!(operators::seed(&e.db, &e.tenant).await?, 0);
    assert_eq!(operators::list(&e.db, &e.tenant).await?, [STAFF]);
    // A clone's list starts from what its buyer listed.
    let clone = clone_of(&e).await?;
    for (user, by) in [(MEMBER, BUYER), (STRANGER, OWNER)] {
        sqlx::query(&e.db.sql(
            "INSERT INTO operators (tenant,chat_id,user_id,added_by,created_at) VALUES (?,?,?,?,?)",
        ))
        .bind(&clone.tenant)
        .bind(HOME)
        .bind(user)
        .bind(by)
        .bind(AT)
        .execute(&e.db.pool)
        .await?;
    }
    assert_eq!(operators::seed(&clone.db, &clone.tenant).await?, 1);
    assert_eq!(operators::list(&clone.db, &clone.tenant).await?, [MEMBER]);
    Ok(())
}

/// On a clone the owner is its buyer: they operate it in every group it
/// serves and keep its list, as the deployment's owners do on theirs. The
/// deployment's owners are nobody there.
#[tokio::test]
async fn a_clone_is_its_buyers() -> Result<()> {
    let (main, groups) = setup().await?;
    let clone = clone_of(&main).await?;
    assert_eq!(standing::owners(&clone.db, &clone.tenant).await?, [BUYER]);
    assert_eq!(standing::owners(&main.db, &main.tenant).await?, [OWNER]);
    // BUYER, a member of nothing, operates the clone in HOST's group; the
    // deployment's owner and its listed do not. A group's creator stands
    // in their own group on a clone too, a step below its buyer (11-11):
    // HOST in ELSEWHERE, OWNER in HOME, as anyone's creator would.
    assert_eq!(
        clone.standing(ELSEWHERE, BUYER, None).await?,
        Some(Standing::Owner)
    );
    clone.bind(ELSEWHERE, BUYER).await?;
    for nobody in [OWNER, STAFF, PRINCIPAL] {
        assert_eq!(clone.standing(ELSEWHERE, nobody, None).await?, None);
    }
    for nobody in [STAFF, HOST, PRINCIPAL] {
        assert_eq!(clone.standing(HOME, nobody, None).await?, None);
    }
    assert_eq!(
        clone.standing(ELSEWHERE, HOST, None).await?,
        Some(Standing::Manager)
    );
    assert_eq!(
        clone.standing(HOME, OWNER, None).await?,
        Some(Standing::Manager)
    );
    // The main bot is not the buyer's.
    assert_eq!(main.standing(HOME, BUYER, None).await?, None);
    // The clone's list is its buyer's, and its own.
    clone.handle(&private(90, BUYER, "/start"), AT).await?;
    clone
        .db
        .set_preferences(&clone.tenant, BUYER, "zh-TW", "Asia/Taipei")
        .await?;
    let page = clone.handle(&private(91, BUYER, "/admins"), AT).await?;
    assert!(text(&page).contains("(0/100)"), "{}", text(&page));
    let asked = clone.handle(&private(92, OWNER, "/admins"), AT).await;
    assert!(refused(&asked, "只限業主"), "{asked:?}");
    operators::add(&clone.db, &clone.tenant, MEMBER, BUYER, AT).await?;
    assert!(!operators::listed(&main.db, &main.tenant, MEMBER).await?);
    // Listed on a clone: where its buyer created the group, or as an
    // administrator of anyone else's.
    assert_eq!(clone.standing(ELSEWHERE, MEMBER, None).await?, None);
    groups.set(ELSEWHERE, MEMBER, "administrator");
    assert_eq!(
        clone.standing(ELSEWHERE, MEMBER, None).await?,
        Some(Standing::Manager)
    );
    groups.set(AWAY, BUYER, "creator");
    groups.set(AWAY, OWNER, "left");
    groups.set(AWAY, STAFF, "left");
    assert_eq!(
        clone.standing(AWAY, MEMBER, None).await?,
        Some(Standing::Manager)
    );
    assert_eq!(main.standing(AWAY, MEMBER, None).await?, None);
    Ok(())
}

/// 原委者 has the advertising of every bot and what clones cost, and
/// nothing in anyone's groups; an owner their own bot, without the
/// advertising; an engineer everything, everywhere.
#[tokio::test]
async fn the_principal_has_the_advertising_and_an_engineer_everything() -> Result<()> {
    let (main, _) = setup().await?;
    let clone = clone_of(&main).await?;
    for (user, id) in [
        (PRINCIPAL, 100),
        (ENGINEER, 101),
        (OWNER, 102),
        (BUYER, 103),
    ] {
        clone.handle(&private(id, user, "/start"), AT).await?;
        clone
            .db
            .set_preferences(&clone.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    let own = |bot: &Engine, user: i64| {
        let (db, tenant) = (bot.db.clone(), bot.tenant.clone());
        async move { standing::private_commands(&db, &tenant, user).await }
    };
    assert_eq!(own(&main, PRINCIPAL).await?, ["ads", "trc20"]);
    assert_eq!(
        own(&main, OWNER).await?,
        ["ai", "admins", "broadcast", "amnesty"]
    );
    assert_eq!(
        own(&main, ENGINEER).await?,
        ["ads", "ai", "trc20", "admins", "broadcast", "amnesty"]
    );
    assert!(own(&main, STAFF).await?.is_empty());
    assert_eq!(own(&clone, PRINCIPAL).await?, ["ads"]);
    assert_eq!(
        own(&clone, BUYER).await?,
        ["ai", "admins", "broadcast", "amnesty"]
    );
    assert_eq!(
        own(&clone, ENGINEER).await?,
        ["ads", "ai", "admins", "broadcast", "amnesty"]
    );
    assert!(own(&clone, OWNER).await?.is_empty());

    let open = |effects: Result<Vec<Effect>>| effects.is_ok_and(|e| !e.is_empty());
    let mut id = 110;
    for (bot, user, command, allowed) in [
        (&main, PRINCIPAL, "/ads", true),
        (&main, PRINCIPAL, "/ai", false),
        (&main, PRINCIPAL, "/admins", false),
        (&main, OWNER, "/ads", false),
        (&main, OWNER, "/trc20", false),
        (&main, OWNER, "/ai", true),
        (&main, OWNER, "/admins", true),
        // 廣播 (10-19): the owners' and a buyer's, like /admins.
        (&main, OWNER, "/broadcast", true),
        (&main, PRINCIPAL, "/broadcast", false),
        (&main, STAFF, "/broadcast", false),
        // 解除 (10-26): the owners' and a buyer's, like /admins.
        (&main, OWNER, "/amnesty", true),
        (&main, STAFF, "/amnesty", false),
        (&main, PRINCIPAL, "/amnesty", false),
        (&clone, BUYER, "/amnesty", true),
        (&clone, OWNER, "/amnesty", false),
        (&main, ENGINEER, "/ads", true),
        (&main, ENGINEER, "/ai", true),
        (&main, ENGINEER, "/admins", true),
        (&clone, PRINCIPAL, "/ads", true),
        // 原委者 keeps the advertising of a clone and nothing of its AI.
        (&clone, PRINCIPAL, "/ai", false),
        (&clone, PRINCIPAL, "/admins", false),
        (&clone, BUYER, "/ads", false),
        (&clone, BUYER, "/ai", true),
        (&clone, BUYER, "/admins", true),
        (&clone, BUYER, "/broadcast", true),
        (&clone, OWNER, "/broadcast", false),
        (&clone, OWNER, "/ads", false),
        (&clone, OWNER, "/ai", false),
        (&clone, OWNER, "/admins", false),
        (&clone, ENGINEER, "/ads", true),
        (&clone, ENGINEER, "/ai", true),
        (&clone, ENGINEER, "/admins", true),
    ] {
        id += 1;
        let answer = bot.handle(&private(id, user, command), AT).await;
        if allowed {
            assert!(open(answer), "{user} {command} on {}", bot.tenant);
        } else {
            assert!(refused(&answer, "只限業主"), "{user} {command}: {answer:?}");
        }
    }
    // /help names what is theirs, and no more.
    let help = |effects: Vec<Effect>| said(&effects);
    let owners = help(main.handle(&private(150, OWNER, "/help"), AT).await?);
    assert!(
        owners.contains("【業主】/ai AI 服務、/admins 授權名單、/broadcast 廣播給啟用人、/amnesty 解除（特赦）（私聊）"),
        "{owners}"
    );
    let principals = help(main.handle(&private(151, PRINCIPAL, "/help"), AT).await?);
    assert!(
        principals.contains("【業主】/ads 廣告管理、/trc20 付費克隆收款（私聊）"),
        "{principals}"
    );
    let buyers = help(clone.handle(&private(152, BUYER, "/help"), AT).await?);
    assert!(
        buyers.contains("【業主】/ai AI 服務、/admins 授權名單、/broadcast 廣播給啟用人、/amnesty 解除（特赦）（私聊）"),
        "{buyers}"
    );
    let staff = help(main.handle(&private(153, STAFF, "/help"), AT).await?);
    assert!(!staff.contains("【業主】"), "{staff}");

    // In a group 原委者 is nobody; an engineer stands as an owner, on the
    // deployment's bot and on a clone alike.
    for bot in [&main, &clone] {
        assert_eq!(bot.standing(ELSEWHERE, PRINCIPAL, None).await?, None);
        assert_eq!(
            bot.standing(ELSEWHERE, ENGINEER, None).await?,
            Some(Standing::Owner)
        );
        bot.require_manage(ELSEWHERE, ENGINEER).await?;
        operators::require_owner(bot, ENGINEER).await?;
        assert!(operators::require_owner(bot, PRINCIPAL).await.is_err());
    }
    // A clone of their own without paying: whoever the deployment names.
    for user in [OWNER, PRINCIPAL, ENGINEER] {
        assert!(standing::clones_freely(user), "{user}");
    }
    assert!(!standing::clones_freely(BUYER));
    assert!(!standing::clones_freely(STAFF));
    Ok(())
}

/// Made an administrator by someone the owners gave nothing (an
/// administrator who did not create the group), the bot is not enabled
/// there, and says how it is; where it already is, nothing changes and
/// nothing is said. The group's creator enables it (11-11).
#[tokio::test]
async fn a_group_enabled_by_nobody_of_the_owners_is_told_how() -> Result<()> {
    let (e, groups) = setup().await?;
    const NEW: i64 = -1009;
    groups.set(NEW, HOST, "creator");
    groups.set(NEW, LOCAL, "administrator");
    groups.set(NEW, STAFF, "member");
    groups.set(NEW, BOT, "bot");
    let told = e.handle(&promoted(200, NEW, LOCAL), AT).await?;
    let line = said(&told);
    assert!(line.contains("還沒啟用"), "{line}");
    assert!(line.contains("/bind"), "{line}");
    assert_eq!(told[0].body["chat_id"], NEW);
    assert!(!bound(&e, NEW).await?);
    // Someone listed who is only a member there enables nothing either.
    let told = e.handle(&promoted(201, NEW, STAFF), AT).await?;
    assert!(said(&told).contains("還沒啟用"));
    assert!(!bound(&e, NEW).await?);
    // Made an administrator by HOST, they do.
    groups.set(NEW, STAFF, "administrator");
    let quiet = e.handle(&promoted(202, NEW, STAFF), AT).await?;
    assert!(quiet.is_empty(), "{quiet:?}");
    assert!(bound(&e, NEW).await?);
    // Enabled already: whoever changes the bot's rights, nothing is said.
    let quiet = e.handle(&promoted(203, NEW, HOST), AT).await?;
    assert!(quiet.is_empty(), "{quiet:?}");
    assert!(bound(&e, NEW).await?);
    // An owner enables any group, a member of it or not.
    const OTHER: i64 = -1010;
    groups.set(OTHER, HOST, "creator");
    groups.set(OTHER, BOT, "bot");
    let quiet = e.handle(&promoted(204, OTHER, OWNER), AT).await?;
    assert!(quiet.is_empty(), "{quiet:?}");
    assert!(bound(&e, OTHER).await?);
    // Its creator enables their own group, by making the bot its
    // administrator (11-11; told 「還沒啟用」 before) or by /bind.
    const OWN: i64 = -1011;
    groups.set(OWN, HOST, "creator");
    groups.set(OWN, BOT, "bot");
    let quiet = e.handle(&promoted(205, OWN, HOST), AT).await?;
    assert!(quiet.is_empty(), "{quiet:?}");
    assert!(bound(&e, OWN).await?);
    Ok(())
}
