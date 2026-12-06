//! 設我為管理員 (10-27, the user: 「每一個外群都要有這個按鈕…自動把業主變成
//! 那個群的管理員…只會在機器人的私聊畫面中出現，而且只對業主 ID 顯示…前提
//! 是外羣的擁有者有給予機器人新增管理員的這個權限。沒有的話，就直接彈出提
//! 示」). The private 群組詳情 panel of a group the owner did not create
//! carries 👑 設我為管理員 for the bot's owners alone; pressed, the bot
//! promotes them with its own rights, or says the group gave it no right to
//! add administrators.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::{Access, ScopedApi},
    bot::{
        api::{ApiError, BotApi, Said},
        engine::Engine,
        operators, promote,
    },
    db::Database,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const AT: i64 = 1_800_000_000;
const BOT: i64 = 99;
/// The bot's owner (GOUER_OWNER_USERS of this test binary).
const OWNER: i64 = 7_710_001;
/// On the bot's 授權名單.
const STAFF: i64 = 7_710_007;
const HOST: i64 = 7_710_050;
/// The owner's own group; HOST's group, where the owner is a plain member;
/// HOST's other group, which the owner left.
const HOME: i64 = -1_007_710_001;
const OUTSIDE: i64 = -1_007_710_002;
const LEFT: i64 = -1_007_710_003;

fn owners() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe {
        std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string());
    });
}

/// Member records by (chat, user); anyone not named is a plain member, the
/// bot an administrator whose right to add administrators is `promotes`'
/// for that group (none by default). The platform refuses a promotion in
/// `refuses`.
#[derive(Default)]
struct Api {
    members: Mutex<HashMap<(i64, i64), Value>>,
    promotes: Mutex<Vec<i64>>,
    refuses: Mutex<Vec<i64>>,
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
                "can_invite_users":true,"can_pin_messages":false,
                "can_promote_members":self.promotes.lock().unwrap().contains(&chat)});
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
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        let chat = body["chat_id"].as_i64().unwrap_or(0);
        Ok(match method {
            "getChatMember" => self.record(chat, body["user_id"].as_i64().unwrap_or(0)),
            "getChat" => json!({"id":chat,"type":"supergroup","title":"Group"}),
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
            "promoteChatMember" if self.refuses.lock().unwrap().contains(&chat) => {
                return Err(ApiError::Rejected {
                    code: 400,
                    retry_after: None,
                });
            }
            "getChatMemberCount" => json!(3),
            "sendMessage" => json!({"message_id":900,"date":AT,"chat":{"id":chat}}),
            _ => json!(true),
        })
    }
    /// A refused promotion comes with the platform's words.
    async fn call_said(&self, method: &str, body: Value) -> Result<Value, Said> {
        let promotion = method == "promoteChatMember";
        self.call(method, body).await.map_err(|error| {
            (
                error,
                promotion.then(|| "Bad Request: ADMINS_TOO_MUCH".to_string()),
            )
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
    setup_in(Access::all()).await
}
/// As deployed on the owner's host (`GOUER_ACCESS=managed`): every call
/// passes the deployment scope first.
async fn setup_in(access: Access) -> Result<(Engine, Arc<Api>)> {
    owners();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    api.set(HOME, OWNER, json!({"status":"creator"}));
    api.set(OUTSIDE, HOST, json!({"status":"creator"}));
    api.set(LEFT, HOST, json!({"status":"creator"}));
    api.set(LEFT, OWNER, json!({"status":"left"}));
    let tenant = uuid::Uuid::new_v4().simple().to_string();
    let scoped: Arc<dyn BotApi> = if access.unrestricted() {
        api.clone()
    } else {
        Arc::new(ScopedApi::new(
            api.clone(),
            db.clone(),
            tenant.clone(),
            access.clone(),
        ))
    };
    let e = Engine {
        db,
        api: scoped,
        tenant,
        bot_id: BOT,
        username: "test_bot".into(),
        access,
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    for chat in [HOME, OUTSIDE, LEFT] {
        e.bind(chat, OWNER).await?;
    }
    operators::add(&e.db, &e.tenant, STAFF, OWNER, AT).await?;
    for user in [OWNER, STAFF] {
        let person: gouer::model::User =
            serde_json::from_value(json!({"id":user,"first_name":format!("U{}", user % 100)}))?;
        e.db.save_user(&e.tenant, &person).await?;
        e.db.set_preferences(&e.tenant, user, "zh-TW", "Asia/Taipei")
            .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn click(id: i64, from: i64, data: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("pc{id}"),"from":{"id":from,"first_name":"Owner"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":from,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"menu"}}})).unwrap()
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
fn button(chat: i64) -> String {
    format!("{}{chat}", promote::PREFIX)
}
async fn audits(e: &Engine, chat: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(&e.db.sql(
        "SELECT COUNT(*) FROM audit_log WHERE tenant=? AND chat_id=? AND user_id=? AND action=?",
    ))
    .bind(&e.tenant)
    .bind(chat)
    .bind(OWNER)
    .bind(promote::AUDIT)
    .fetch_one(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn the_button_is_the_owners_in_groups_they_did_not_create() -> Result<()> {
    let (e, api) = setup().await?;
    // The owner's own group: nothing to be promoted to.
    let effects = e
        .handle(&click(1, OWNER, &format!("manage:{HOME}")), AT)
        .await?;
    assert!(!callbacks(&effects).contains(&button(HOME)), "{effects:?}");
    // HOST's group, where the owner is a plain member.
    let effects = e
        .handle(&click(2, OWNER, &format!("manage:{OUTSIDE}")), AT)
        .await?;
    assert!(
        callbacks(&effects).contains(&button(OUTSIDE)),
        "{effects:?}"
    );
    assert!(
        text(&effects).contains("👑") || {
            effects.iter().any(|x| {
                x.body["reply_markup"]["inline_keyboard"]
                    .to_string()
                    .contains("設我為管理員")
            })
        }
    );
    // Still there once an administrator (rights may be topped up).
    api.set(
        OUTSIDE,
        OWNER,
        json!({"status":"administrator","can_delete_messages":true}),
    );
    e.lookups.put_member(
        OUTSIDE,
        OWNER,
        json!({"status":"administrator","user":{"id":OWNER}}),
        AT,
    );
    let effects = e
        .handle(&click(3, OWNER, &format!("manage:{OUTSIDE}")), AT)
        .await?;
    assert!(
        callbacks(&effects).contains(&button(OUTSIDE)),
        "{effects:?}"
    );
    // Someone on the 授權名單 opens the owner's group's panel and sees no
    // such button: it is the owners'.
    let effects = e
        .handle(&click(4, STAFF, &format!("manage:{HOME}")), AT)
        .await?;
    assert!(
        callbacks(&effects).iter().any(|c| c.starts_with("m:")),
        "panel opens: {effects:?}"
    );
    assert!(!callbacks(&effects).contains(&button(HOME)), "{effects:?}");
    Ok(())
}

#[tokio::test]
async fn without_the_right_an_alert_and_nothing_sent() -> Result<()> {
    let (e, api) = setup().await?;
    let effects = e.handle(&click(1, OWNER, &button(OUTSIDE)), AT).await?;
    let shown = text(&effects);
    assert!(shown.contains("新增管理員"), "{effects:?}");
    assert!(shown.contains("並沒有被賦予"), "{effects:?}");
    assert!(api.calls("promoteChatMember").is_empty());
    assert_eq!(audits(&e, OUTSIDE).await?, 0);
    // The panel is drawn again under the alert.
    assert!(
        callbacks(&effects).contains(&button(OUTSIDE)),
        "{effects:?}"
    );
    Ok(())
}

#[tokio::test]
async fn with_the_right_the_owner_is_promoted_with_the_bots_rights() -> Result<()> {
    let (e, api) = setup().await?;
    api.promotes.lock().unwrap().push(OUTSIDE);
    let effects = e.handle(&click(1, OWNER, &button(OUTSIDE)), AT).await?;
    let sent = api.calls("promoteChatMember");
    assert_eq!(sent.len(), 1, "{effects:?}");
    assert_eq!(sent[0]["chat_id"], OUTSIDE);
    assert_eq!(sent[0]["user_id"], OWNER);
    assert_eq!(sent[0]["can_manage_chat"], true);
    assert_eq!(sent[0]["can_promote_members"], true);
    assert_eq!(sent[0]["can_restrict_members"], true);
    assert_eq!(sent[0]["can_delete_messages"], true);
    // Not the bot's: not passed on.
    assert_eq!(sent[0]["can_pin_messages"], false);
    assert_eq!(sent[0]["can_change_info"], false);
    assert_eq!(sent[0]["is_anonymous"], false);
    assert!(text(&effects).contains("已把你設為"), "{effects:?}");
    assert_eq!(audits(&e, OUTSIDE).await?, 1);
    // The platform refusing is said, not hidden.
    api.refuses.lock().unwrap().push(OUTSIDE);
    let effects = e.handle(&click(2, OWNER, &button(OUTSIDE)), AT).await?;
    assert!(text(&effects).contains("拒絕"), "{effects:?}");
    // Named plainly, with the platform's own words (11-15).
    assert!(text(&effects).contains("管理員已滿"), "{effects:?}");
    assert!(text(&effects).contains("ADMINS_TOO_MUCH"), "{effects:?}");
    assert_eq!(audits(&e, OUTSIDE).await?, 1);
    Ok(())
}

/// 11-15 補六十八: on the owner's host (managed scope) the promotion was
/// refused by the scope itself, every press, and called Telegram's refusal.
#[tokio::test]
async fn under_the_managed_scope_the_promotion_is_sent() -> Result<()> {
    let (e, api) = setup_in(Access::managed()).await?;
    api.promotes.lock().unwrap().push(OUTSIDE);
    let effects = e.handle(&click(1, OWNER, &button(OUTSIDE)), AT).await?;
    let sent = api.calls("promoteChatMember");
    assert_eq!(sent.len(), 1, "{effects:?}");
    assert_eq!(sent[0]["user_id"], OWNER);
    assert!(text(&effects).contains("已把你設為"), "{effects:?}");
    assert!(!text(&effects).contains("拒絕"), "{effects:?}");
    assert_eq!(audits(&e, OUTSIDE).await?, 1);
    Ok(())
}

#[tokio::test]
async fn the_creator_the_absent_and_everyone_else() -> Result<()> {
    let (e, api) = setup().await?;
    api.promotes.lock().unwrap().extend([HOME, LEFT, OUTSIDE]);
    // The owner created HOME: nothing to give.
    let effects = e.handle(&click(1, OWNER, &button(HOME)), AT).await?;
    assert!(text(&effects).contains("群主"), "{effects:?}");
    // The owner left LEFT: join first.
    let effects = e.handle(&click(2, OWNER, &button(LEFT)), AT).await?;
    assert!(text(&effects).contains("先加入"), "{effects:?}");
    // Someone on the 授權名單 is not an owner.
    let refused = e
        .handle(&click(3, STAFF, &button(OUTSIDE)), AT)
        .await
        .err()
        .map(|error| error.to_string())
        .unwrap_or_default();
    assert!(refused.contains("只限業主"), "{refused}");
    assert!(api.calls("promoteChatMember").is_empty());
    Ok(())
}
