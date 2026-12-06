//! 人群權限分組 (10-10), where the deployment names no owner at all (this
//! test binary sets none): a bot nobody owns is each group's creator's,
//! group by group. The creator stands as its owner there; nobody is listed,
//! and the platform's other ranks give nothing, as on an owned bot.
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
    moderation::{moderators, rules::LinkBlockSettings},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// HOST created HERE and GUEST created THERE; FULL administers HERE with
/// every right; MEMBER is a member of both.
const HERE: i64 = -1001;
const THERE: i64 = -1002;
const HOST: i64 = 50;
const GUEST: i64 = 51;
const FULL: i64 = 7;
const MEMBER: i64 = 12;

#[derive(Default)]
struct Groups(Mutex<HashMap<(i64, i64), &'static str>>);
impl Groups {
    fn set(&self, chat: i64, user: i64, status: &'static str) {
        self.0.lock().unwrap().insert((chat, user), status);
    }
}
#[async_trait]
impl BotApi for Groups {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        Ok(match method {
            "getChatMember" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let user = body["user_id"].as_i64().unwrap();
                match self.0.lock().unwrap().get(&(chat, user)).copied() {
                    // Every right an administrator's record carries.
                    Some("bot" | "administrator") => {
                        json!({"status":"administrator","user":{"id":user},
                        "can_change_info":true,"can_delete_messages":true,
                        "can_restrict_members":true,"can_invite_users":true,
                        "can_pin_messages":true,"can_manage_video_chats":true,
                        "can_promote_members":true})
                    }
                    status => json!({"status":status.unwrap_or("left"),"user":{"id":user}}),
                }
            }
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"Group",
                "permissions":{"can_send_messages":true}}),
            "getChatAdministrators" => {
                let chat = body["chat_id"].as_i64().unwrap();
                let creator = self
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|((c, _), status)| *c == chat && **status == "creator")
                    .map(|((_, user), _)| *user)
                    .unwrap_or(0);
                json!([{"status":"creator","user":{"id":creator}}])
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
    assert!(
        std::env::var("GOUER_OWNER_USERS").is_err(),
        "this test binary is for a deployment that names no owner"
    );
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let groups = Arc::new(Groups::default());
    for (chat, user, status) in [
        (HERE, HOST, "creator"),
        (HERE, FULL, "administrator"),
        (HERE, MEMBER, "member"),
        (HERE, GUEST, "member"),
        (HERE, BOT, "bot"),
        (THERE, GUEST, "creator"),
        (THERE, MEMBER, "member"),
        (THERE, BOT, "bot"),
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
    e.bind(HERE, HOST).await?;
    e.handle(&private(1, HOST, "/start"), AT).await?;
    e.db.set_preferences(&e.tenant, HOST, "zh-TW", "Asia/Taipei")
        .await?;
    Ok((e, groups))
}
fn private(id: i64, from: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":from,"first_name":format!("U{from}")},"text":text}})).unwrap()
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":from,"first_name":format!("U{from}")},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
}
fn group(text: &str, actor: i64, chat: i64, to: Option<i64>, id: i64) -> Update {
    let mut message = json!({"message_id":id,"date":AT,
        "from":{"id":actor,"first_name":format!("U{actor}")},"chat":{"id":chat,"type":"supergroup"},"text":text});
    if let Some(to) = to {
        message["reply_to_message"] = json!({"message_id":id - 1,"date":AT,"chat":{"id":chat,"type":"supergroup"},
            "from":{"id":to,"is_bot":false,"first_name":format!("U{to}")},"text":"hi"});
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
fn promoted(id: i64, chat: i64, by: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"my_chat_member":{
        "chat":{"id":chat,"type":"supergroup","title":"Group"},
        "from":{"id":by,"first_name":format!("U{by}")},"date":AT,
        "old_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":"member"},
        "new_chat_member":{"user":{"id":BOT,"is_bot":true,"first_name":"Bot"},"status":"administrator"}}}))
    .unwrap()
}
fn said(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_bot_nobody_owns_is_each_groups_creators() -> Result<()> {
    let (e, _) = setup().await?;
    assert!(standing::owners(&e.db, &e.tenant).await?.is_empty());
    // The creator stands as the group's owner, by word, command and panel.
    assert_eq!(e.standing(HERE, HOST, None).await?, Some(Standing::Owner));
    assert_eq!(
        e.standing(HERE, HOST, Some(AT)).await?,
        Some(Standing::Owner)
    );
    e.require_manage(HERE, HOST).await?;
    moderators::require_owner(&e, HERE, HOST).await?;
    // Only there: the creator of another group is a member here.
    assert_eq!(e.standing(HERE, GUEST, None).await?, None);
    assert_eq!(e.standing(THERE, GUEST, None).await?, Some(Standing::Owner));
    assert_eq!(e.standing(THERE, HOST, None).await?, None);
    // The platform's other ranks give nothing, every right or not.
    for nobody in [FULL, MEMBER] {
        assert_eq!(e.standing(HERE, nobody, None).await?, None);
        assert!(e.require_manage(HERE, nobody).await.is_err());
    }
    // Nobody is listed on a bot without owners: a row on its list gives
    // nothing, and the list has no owner to keep it.
    operators::add(&e.db, &e.tenant, FULL, HOST, AT).await?;
    assert_eq!(e.standing(HERE, FULL, None).await?, None);
    assert!(operators::require_owner(&e, HOST).await.is_err());
    let asked = e.handle(&private(10, HOST, "/admins"), AT).await;
    assert!(
        asked
            .as_ref()
            .is_err_and(|error| error.to_string().contains("只限業主")),
        "{asked:?}"
    );
    let told = e
        .handle(&group("/addadmin", HOST, HERE, Some(MEMBER), 12), AT)
        .await?;
    assert!(said(&told).contains("只有業主可以增刪授權名單"), "{told:?}");
    assert!(!operators::listed(&e.db, &e.tenant, MEMBER).await?);
    // The list is not started: it will be when the bot gets an owner.
    assert_eq!(operators::seed(&e.db, &e.tenant).await?, 0);
    let marked: Option<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM settings WHERE tenant=? AND chat_id=0 AND module='operators'"),
    )
    .bind(&e.tenant)
    .fetch_optional(&e.db.pool)
    .await?;
    assert!(marked.is_none(), "{marked:?}");
    Ok(())
}

#[tokio::test]
async fn the_creator_keeps_what_was_the_creators_alone() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(HERE);
    // The door, the creator's by default: open to the creator, refused to
    // an administrator.
    e.db.put_settings(
        &scope,
        "linkblock",
        &LinkBlockSettings {
            enabled: true,
            ..Default::default()
        },
    )
    .await?;
    let refused = e.handle(&group("开门", FULL, HERE, None, 20), AT).await?;
    assert!(said(&refused).contains("只有業主可以開門"), "{refused:?}");
    let opened = e.handle(&group("开门", HOST, HERE, None, 22), AT).await?;
    assert!(said(&opened).contains("已開門"), "{opened:?}");
    // 加白: the creator's; an administrator is told so.
    let told = e
        .handle(&group("加白", FULL, HERE, Some(MEMBER), 24), AT)
        .await?;
    assert!(said(&told).contains("你沒有業主的授權"), "{told:?}");
    e.handle(&group("加白", HOST, HERE, Some(MEMBER), 26), AT)
        .await?;
    let cleanup: gouer::moderation::rules::CleanupSettings =
        e.db.settings(&scope, "cleanup").await?;
    assert_eq!(cleanup.whitelist, [MEMBER]);
    // 控制權限 says whose the group is, and offers no list of the bot's.
    let page = e
        .handle(&click(30, HOST, &format!("perm:{HERE}")), AT)
        .await?;
    let shown = page
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("a page");
    let text = shown.body["text"].as_str().unwrap();
    for part in ["群主", "這台機器人沒有設定業主", "Telegram 管理員"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("授權名單</b>（"), "{text}");
    assert!(
        !shown.body["reply_markup"]
            .to_string()
            .contains(&format!("\"ops:{HERE}\"")),
        "{shown:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_group_is_enabled_by_its_creator_alone() -> Result<()> {
    let (e, groups) = setup().await?;
    let bound = |chat: i64| {
        let (db, tenant) = (e.db.clone(), e.tenant.clone());
        async move {
            let active: Option<i64> = sqlx::query_scalar(
                &db.sql("SELECT active FROM chats WHERE tenant=? AND chat_id=?"),
            )
            .bind(&tenant)
            .bind(chat)
            .fetch_optional(&db.pool)
            .await?;
            anyhow::Ok(active == Some(1))
        }
    };
    // Made an administrator by a member with the right to: not enabled,
    // and told who enables it.
    groups.set(THERE, FULL, "administrator");
    let told = e.handle(&promoted(40, THERE, FULL), AT).await?;
    assert!(said(&told).contains("要由群主在這裡傳送 /bind"), "{told:?}");
    assert!(!bound(THERE).await?);
    // By its creator: enabled, without a word.
    let quiet = e.handle(&promoted(41, THERE, GUEST), AT).await?;
    assert!(quiet.is_empty(), "{quiet:?}");
    assert!(bound(THERE).await?);
    Ok(())
}
