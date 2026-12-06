//! A8 stage two (from the reference bot's recording): warn-first penalties with
//! an escalation, notices that delete themselves, and keyword reply settings.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::Update,
    moderation::warnings,
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 2;
const MEMBER: i64 = 42;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
}
impl Api {
    fn called(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
                }
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "sendMessage" => {
                json!({"message_id":900+self.sequence.fetch_add(1, Ordering::SeqCst),"date":AT,"chat":{"id":body["chat_id"]}})
            }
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
        bot_id: 99,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
fn group_message(id: i64, extra: Value) -> Update {
    let mut message = json!({"message_id":id,"date":AT,"chat":{"id":CHAT,"type":"supergroup"},"from":{"id":MEMBER,"first_name":"Member"},"text":"hello"});
    for (k, v) in extra.as_object().unwrap() {
        message[k] = v.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":message})).unwrap()
}
async fn pump(e: &Engine) -> Result<()> {
    while let Some(job) = e.db.claim_job(&e.tenant, AT).await? {
        execute_job_at(e, &job, AT).await?;
    }
    Ok(())
}

#[tokio::test]
async fn warn_first_deletes_and_warns_then_escalates_at_the_limit() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &json!({"enabled":true,"contacts":true,"penalty":"warn","warn_limit":2,"warn_action":"mute","mute_seconds":3600,"notice_after":30}),
    )
    .await?;
    let contact = |id| group_message(id, json!({"contact":{"phone_number":"1","first_name":"X"}}));
    // First violation: the message goes, a warning is counted and announced.
    let first = e.handle(&contact(1), AT).await?;
    let delete = first
        .iter()
        .find(|x| x.method == "deleteMessage")
        .expect("the message is deleted");
    assert_eq!(delete.body["_automatic_moderation"]["penalty"], "delete");
    assert_eq!(delete.body["_automatic_moderation"]["configured"], "warn");
    let notice = first
        .iter()
        .find(|x| x.method == "sendMessage")
        .expect("a warning notice");
    assert!(notice.body["text"].as_str().unwrap().contains("(1/2)"));
    assert_eq!(notice.body["_after_send"]["delete_after"], 30);
    assert!(first.iter().all(|x| x.method != "restrictChatMember"));
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 1);
    // Second violation reaches the limit: mute, count reset, and the guarded
    // actions pass their preflight (the configured penalty is still `warn`).
    let second = contact(2);
    e.db.receive(&e.tenant, &second).await?;
    e.process(&second, AT).await?;
    pump(&e).await?;
    let mutes = api.called("restrictChatMember");
    assert_eq!(mutes.len(), 1, "{:?}", api.calls.lock().unwrap());
    assert_eq!(mutes[0]["user_id"], MEMBER);
    assert!(
        api.called("deleteMessage")
            .iter()
            .any(|b| b["message_id"] == 2)
    );
    assert!(
        api.called("sendMessage")
            .iter()
            .any(|b| b["text"].as_str().unwrap_or("").contains("2/2"))
    );
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    Ok(())
}

#[tokio::test]
async fn plain_penalties_are_unchanged_by_the_warn_fields() -> Result<()> {
    let (e, _) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &json!({"enabled":true,"contacts":true,"penalty":"mute","mute_seconds":600}),
    )
    .await?;
    let effects = e
        .handle(
            &group_message(3, json!({"contact":{"phone_number":"1","first_name":"X"}})),
            AT,
        )
        .await?;
    let mute = effects
        .iter()
        .find(|x| x.method == "restrictChatMember")
        .expect("mute");
    assert_eq!(mute.body["_automatic_moderation"]["penalty"], "mute");
    assert!(
        mute.body["_automatic_moderation"]
            .get("configured")
            .is_none()
    );
    assert!(effects.iter().all(|x| x.method != "sendMessage"));
    assert_eq!(warnings::count(&e, &e.scope(CHAT), MEMBER).await?, 0);
    Ok(())
}

#[tokio::test]
async fn keyword_replies_follow_their_switch_timer_and_delete_previous() -> Result<()> {
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "keywords",
        &json!([{"id":"k1","enabled":true,"keywords":["hello"],"content":{"text":"Hi there"}}]),
    )
    .await?;
    // Default: replies are on and stay.
    let effects = e.handle(&group_message(10, json!({})), AT).await?;
    let reply = effects
        .iter()
        .find(|x| x.body["text"] == "Hi there")
        .expect("reply");
    assert!(reply.body.get("_after_send").is_none());
    // Switched off: no reply (and the legacy keyword list is untouched).
    e.db.put_settings(&e.scope(CHAT), "kwreply", &json!({"enabled":false}))
        .await?;
    let effects = e.handle(&group_message(11, json!({})), AT).await?;
    assert!(effects.iter().all(|x| x.body["text"] != "Hi there"));
    // Timed and replacing: the second reply deletes the first once delivered.
    e.db.put_settings(
        &e.scope(CHAT),
        "kwreply",
        &json!({"enabled":true,"delete_after":300,"delete_previous":true}),
    )
    .await?;
    for id in [12, 13] {
        let update = group_message(id, json!({}));
        e.db.receive(&e.tenant, &update).await?;
        e.process(&update, AT).await?;
        pump(&e).await?;
    }
    let replies: Vec<i64> = api
        .called("sendMessage")
        .iter()
        .zip(900..)
        .filter(|(b, _)| b["text"] == "Hi there")
        .map(|(_, id)| id)
        .collect();
    assert_eq!(replies.len(), 2);
    let deleted: Vec<Value> = api.called("deleteMessages");
    assert!(
        deleted
            .iter()
            .any(|b| b["message_ids"] == json!([replies[0]])),
        "{deleted:?}"
    );
    Ok(())
}

#[test]
fn start_screen_shows_only_well_formed_sponsor_links() {
    use gouer::bot::{
        ads::{Ads, Sponsor},
        home::{self, Home},
    };
    let sponsor = |text: &str, url: &str| Sponsor {
        text: text.into(),
        url: url.into(),
    };
    let ads = Ads {
        sponsors: vec![
            sponsor("贊助 A", "https://a.example/?x=1&y=2"),
            sponsor("壞連結", "javascript:alert(1)"),
            sponsor(" 空白 ", "https://b.example/x"),
            sponsor("", "https://empty.example"),
            sponsor("B", "tg://resolve?domain=x"),
            sponsor("C", "https://c.example"),
            sponsor("D", "https://d.example"),
            sponsor("E", "https://e.example"),
        ],
        official: " https://t.me/official ".into(),
        ..Default::default()
    };
    let config = Home::from_ads(&ads);
    let texts: Vec<&str> = config.sponsors.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        texts,
        vec!["贊助 A", "空白", "B", "C", "D"],
        "at most five, bad links and empty texts dropped"
    );
    assert_eq!(config.official.as_deref(), Some("https://t.me/official"));
    assert!(
        Home::from_ads(&Ads {
            official: "http://insecure.example".into(),
            ..Default::default()
        })
        .official
        .is_none()
    );
    let text = home::greeting("zh-TW", 7, "兔子 <&>", "demo_bot", &config);
    assert!(text.contains("嗨，<a href=\"tg://user?id=7\">兔子 &lt;&amp;&gt;</a>！"));
    assert!(text.contains("@demo_bot"));
    assert!(text.contains("我們的贊助商："));
    // `&` inside a link is escaped, or the whole start screen fails to parse.
    assert!(text.contains("<a href=\"https://a.example/?x=1&amp;y=2\">贊助 A</a>"));
    let rows = home::rows("zh-CN", 7, &config);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3][0]["url"], "https://t.me/official");
    assert!(rows[3][0].get("callback_data").is_none());
    // Nothing set: no sponsor block, no official row.
    let bare = Home::from_ads(&Ads::default());
    assert!(!home::greeting("zh-CN", 7, "", "demo_bot", &bare).contains("赞助商"));
    assert_eq!(home::rows("zh-CN", 7, &bare).len(), 3);
}

#[tokio::test]
async fn channels_and_groups_are_listed_apart_with_add_links() -> Result<()> {
    let (e, _) = setup().await?;
    sqlx::query(&e.db.sql(
        "INSERT INTO chats (tenant,chat_id,kind,title,owner_id,active) VALUES (?,?,'channel','測試頻道',?,1)",
    ))
    .bind(&e.tenant)
    .bind(-2001i64)
    .bind(OWNER)
    .execute(&e.db.pool)
    .await?;
    let click = |id: i64, data: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
    };
    let list = |effects: &[gouer::model::Effect]| -> String {
        effects
            .iter()
            .find(|x| x.body.get("reply_markup").is_some())
            .unwrap()
            .body
            .to_string()
    };
    let groups = list(&e.handle(&click(1, "groups:0"), AT).await?);
    assert!(groups.contains(&format!("manage:{CHAT}")));
    assert!(!groups.contains("manage:-2001"));
    assert!(groups.contains("startgroup=true"));
    assert!(groups.contains("\"home\""));
    let channels = list(&e.handle(&click(2, "channels:0"), AT).await?);
    assert!(channels.contains("manage:-2001"));
    assert!(!channels.contains(&format!("manage:{CHAT}")));
    assert!(channels.contains("startchannel=true"));
    // The lottery hub returns with 🏠 返回首頁 (reference screenshot).
    let lottery = list(
        &e.handle(&click(3, &format!("m:{CHAT}:lottery")), AT)
            .await?,
    );
    assert!(lottery.contains("🏠 返回首頁"));
    Ok(())
}

/// 群組清單逐群顏色 (10-26, the user: the groups under 設置群組 were all the
/// default green and should take colors, set on the web): each group's own
/// color, else the list's; 無色 is sent as no color at all; the page
/// buttons are their own, so the home page's 設置群組 color no longer
/// reaches them.
#[tokio::test]
async fn the_group_list_takes_each_groups_own_color() -> Result<()> {
    use gouer::bot::style::{self, Choice};
    let (e, _) = setup().await?;
    for n in 1..=11i64 {
        sqlx::query(&e.db.sql(
            "INSERT INTO chats (tenant,chat_id,kind,title,owner_id,active) VALUES (?,?,'supergroup',?,?,1)",
        ))
        .bind(&e.tenant)
        .bind(-3000 - n)
        .bind(format!("群{n}"))
        .bind(OWNER)
        .execute(&e.db.pool)
        .await?;
    }
    style::set_chosen(
        e.bot_id,
        std::collections::HashMap::from([
            (style::directory_key(-3011), Choice::Color("danger")),
            (style::directory_key(-3010), Choice::Plain),
            (style::DIR_GROUPS.to_owned(), Choice::Color("primary")),
            // The home page's 設置群組, as the owner chose it live (10-26).
            ("cb:groups:#".to_owned(), Choice::Plain),
        ]),
    );
    let click = |id: i64, data: &str| -> Update {
        serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,"message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},"from":{"id":99,"is_bot":true},"text":"menu"}}})).unwrap()
    };
    let listed = e.handle(&click(1, "groups:0"), AT).await?;
    let list = listed
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .unwrap()
        .clone();
    let button = |body: &Value, data: &str| -> Value {
        body["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap().clone())
            .find(|b| b["callback_data"] == data)
            .unwrap_or_else(|| panic!("{data} in {body}"))
    };
    assert_eq!(button(&list.body, "manage:-3011")["style"], "danger");
    assert_eq!(button(&list.body, "manage:-3010")["style"], "none");
    assert_eq!(button(&list.body, "manage:-3009")["style"], "primary");
    assert!(button(&list.body, "groups:1:nav").get("style").is_none());
    // As it leaves for Telegram: 無色 is no color, nothing added in its
    // place; the page button takes the deployment's color, not the home
    // page button's 無色.
    let mut body = list.body.clone();
    style::paint_for(e.bot_id, &mut body);
    assert!(
        button(&body, "manage:-3010").get("style").is_none(),
        "{body}"
    );
    assert_eq!(button(&body, "manage:-3011")["style"], "danger");
    assert_eq!(button(&body, "groups:1:nav")["style"], "success");
    // The next page opens from its button, the way back from it too.
    let next = e.handle(&click(2, "groups:1:nav"), AT).await?;
    assert!(
        next.iter()
            .any(|x| x.body.to_string().contains("groups:0:nav")),
        "{next:?}"
    );
    style::set_chosen(e.bot_id, std::collections::HashMap::new());
    Ok(())
}
