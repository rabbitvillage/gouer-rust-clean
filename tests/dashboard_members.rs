//! 網頁後台「成員與紀錄」(1.1 補五十五, F 成員): the member list and a
//! member's card, a member action proposed and confirmed from the page as
//! the member panel does (the same checks, the same queued jobs) and on the
//! moderation log as the web's, the person's own actions, 處置紀錄 narrowed
//! by member, action, source and time, 警告紀錄 with 撤銷一次, who the
//! records say is banned, and the group's shared blacklist entries; each
//! only for whoever may operate the bot in the group.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    dashboard::{self, auth},
    db::{Database, now},
    model::{Update, User},
    moderation::{
        member_actions as actions,
        modlog::{self, Entry},
    },
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Once},
};

const CHAT: i64 = -1001;
const OWNER: i64 = 2;
const MEMBER: i64 = 7;
const OTHER: i64 = 8;
const ADMIN: i64 = 5;
const BOT: i64 = 99;

/// OWNER is the bot's owner (GOUER_OWNER_USERS) in this test binary.
static SET: Once = Once::new();
fn deployment() {
    SET.call_once(|| {
        unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) };
    });
}

/// Telegram as these tests see it: members by their status, the bot an
/// administrator that may restrict, every change recorded and carried out.
#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    members: Mutex<HashMap<i64, Value>>,
    kind: Mutex<Option<String>>,
}
impl Api {
    fn member(&self, id: i64, status: &str) {
        self.members.lock().unwrap().insert(
            id,
            json!({"status":status,"user":{"id":id,"first_name":format!("U{id}")},"is_member":true}),
        );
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
            "getChatMember" => {
                let id = body["user_id"].as_i64().unwrap_or(0);
                if let Some(member) = self.members.lock().unwrap().get(&id) {
                    return Ok(member.clone());
                }
                match id {
                    OWNER => json!({"status":"creator","user":{"id":OWNER}}),
                    ADMIN => json!({"status":"administrator","user":{"id":ADMIN}}),
                    BOT => {
                        json!({"status":"administrator","user":{"id":BOT},"can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true})
                    }
                    _ => json!({"status":"member","user":{"id":id,"first_name":format!("U{id}")}}),
                }
            }
            "getChat" => {
                json!({"id":body["chat_id"],"type":self.kind.lock().unwrap().as_deref().unwrap_or("supergroup"),"title":"測試群","permissions":{"can_send_messages":true}})
            }
            "getChatMemberCount" => json!(3),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "getMe" => json!({"id":BOT,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            "banChatMember" => {
                self.member(body["user_id"].as_i64().unwrap(), "kicked");
                json!(true)
            }
            "unbanChatMember" => {
                self.member(body["user_id"].as_i64().unwrap(), "left");
                json!(true)
            }
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":now(),"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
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
async fn setup() -> Result<(Engine, Arc<Api>)> {
    deployment();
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
    for (id, name, username) in [
        (OWNER, "業主", ""),
        (MEMBER, "小明", "xiaoming"),
        (OTHER, "阿華", ""),
    ] {
        e.db.save_user(
            &e.tenant,
            &User {
                id,
                first_name: name.into(),
                username: username.into(),
                ..Default::default()
            },
        )
        .await?;
    }
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// A message of `user` in CHAT the bot saw at `at`.
async fn seen(e: &Engine, user: i64, message: i64, at: i64) -> Result<()> {
    sqlx::query(&e.db.sql("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)"))
        .bind(&e.tenant).bind(CHAT).bind(user).bind(message).bind(at).execute(&e.db.pool).await?;
    Ok(())
}
async fn serve(e: &Engine) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = dashboard::Config::parse(
        &format!("http://{address}"),
        &address.to_string(),
        &e.tenant,
        false,
        7,
        "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    )
    .unwrap();
    let app = dashboard::router(e.clone(), Arc::default(), config);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}
/// A browser on the page, signed in as one person.
struct Browser {
    base: String,
    cookie: String,
    client: reqwest::Client,
}
impl Browser {
    async fn new(e: &Engine, base: &str, user: i64) -> Result<Self> {
        let token = auth::open(&e.db, &e.tenant, user, "link", "", 7, now()).await?;
        Ok(Self {
            base: base.to_owned(),
            cookie: format!("gouer_dashboard={token}"),
            client: reqwest::Client::new(),
        })
    }
    async fn get(&self, path: &str) -> Result<(u16, Value)> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .json(&body)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
}
fn request() -> String {
    format!("web:{}", uuid::Uuid::new_v4())
}
/// The member jobs queued, by id.
async fn member_jobs(e: &Engine) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT id,body FROM jobs WHERE tenant=? AND id LIKE 'member:%' ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?)
}
/// Every job due now carried out, as the job runner does (it records what
/// the platform accepted on the moderation log).
async fn run_jobs(e: &Engine) -> Result<()> {
    let at = now();
    while let Some(job) = e.db.claim_job(&e.tenant, at + 1).await? {
        execute_job_at(e, &job, at).await?;
    }
    Ok(())
}
fn callback(data: &str, actor: i64, id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"callback_query":{"id":format!("cb-{id}"),"from":{"id":actor,"first_name":"Admin"},"message":{"message_id":11,"date":now(),"chat":{"id":actor,"type":"private"},"from":{"id":BOT,"is_bot":true},"text":"Old menu"},"data":data}})).unwrap()
}

#[tokio::test]
async fn the_member_list_is_the_seen_people_searched_and_paged_for_operators_only() -> Result<()> {
    let (e, _) = setup().await?;
    let at = now();
    seen(&e, MEMBER, 1, at - 10).await?;
    seen(&e, OTHER, 2, at - 20).await?;
    seen(&e, OWNER, 3, at - 5).await?;
    for n in 0..25 {
        seen(&e, 1000 + n, 10 + n, at - 100 - n).await?;
    }
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, list) = owner.json_list(&format!("/api/g/{CHAT}/members")).await?;
    assert_eq!(status, 200);
    // The latest first, never the person asking (nor the bot); a page of 20.
    let rows = list["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[0]["id"], MEMBER);
    assert_eq!(rows[0]["name"], "小明");
    assert_eq!(rows[0]["username"], "xiaoming");
    assert_eq!(rows[1]["id"], OTHER);
    assert!(rows.iter().all(|r| r["id"] != OWNER));
    assert_eq!(list["total"], 27);
    assert_eq!(list["supergroup"], true);
    let (_, second) = owner
        .json_list(&format!("/api/g/{CHAT}/members?page=1"))
        .await?;
    assert_eq!(second["rows"].as_array().unwrap().len(), 7);
    // A search by name, by @username (and its exact person), by id.
    let (_, found) = owner
        .json_list(&format!("/api/g/{CHAT}/members?q=%E9%98%BF"))
        .await?;
    assert_eq!(found["total"], 1);
    assert_eq!(found["rows"][0]["id"], OTHER);
    let (_, found) = owner
        .json_list(&format!("/api/g/{CHAT}/members?q=%40xiaoming"))
        .await?;
    assert_eq!(found["rows"][0]["id"], MEMBER);
    assert_eq!(found["exact"]["id"], MEMBER);
    let (_, found) = owner
        .json_list(&format!("/api/g/{CHAT}/members?q=424242"))
        .await?;
    // Anyone by their number, as the panel's 查找成員 takes it.
    assert_eq!(found["total"], 0);
    assert_eq!(found["exact"]["id"], 424242);
    // Someone who may not operate the bot here sees nothing.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, refused) = member.json_list(&format!("/api/g/{CHAT}/members")).await?;
    assert_eq!(status, 403);
    assert_eq!(refused["error"], "forbidden");
    Ok(())
}

impl Browser {
    async fn json_list(&self, path: &str) -> Result<(u16, Value)> {
        self.get(path).await
    }
}

#[tokio::test]
async fn a_members_card_offers_what_the_member_panel_offers() -> Result<()> {
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, card) = owner
        .get(&format!("/api/g/{CHAT}/members/{MEMBER}"))
        .await?;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["name"], "U7");
    assert_eq!(card["status"], "member");
    assert_eq!(card["actions"], json!(["mute", "ban", "kick"]));
    assert_eq!(card["timed"], json!(["mute", "ban"]));
    assert_eq!(card["warnings"]["count"], 0);
    assert_eq!(card["warnings"]["limit"], 3);
    assert_eq!(card["points"]["enabled"], false);
    // Nothing for an administrator, nor for oneself.
    let (_, card) = owner.get(&format!("/api/g/{CHAT}/members/{ADMIN}")).await?;
    assert_eq!(card["actions"], json!([]));
    let (_, card) = owner.get(&format!("/api/g/{CHAT}/members/{OWNER}")).await?;
    assert_eq!(card["actions"], json!([]));
    assert_eq!(card["self"], true);
    // A banned member can be unbanned only; a basic group mutes nobody.
    api.member(OTHER, "kicked");
    let (_, card) = owner.get(&format!("/api/g/{CHAT}/members/{OTHER}")).await?;
    assert_eq!(card["actions"], json!(["unban"]));
    *api.kind.lock().unwrap() = Some("group".into());
    e.lookups.forget_chat(CHAT);
    let (_, card) = owner.get(&format!("/api/g/{CHAT}/members/9")).await?;
    assert_eq!(card["actions"], json!(["ban", "kick"]));
    assert_eq!(card["timed"], json!([]));
    // The Telegram panel offers the same buttons, as before.
    *api.kind.lock().unwrap() = None;
    e.lookups.forget_chat(CHAT);
    let effects = e
        .handle(
            &callback(&format!("member:{CHAT}:{MEMBER}"), OWNER, 1),
            now(),
        )
        .await?;
    let panel = effects
        .iter()
        .find(|x| x.body.get("reply_markup").is_some())
        .unwrap();
    let data: Vec<&str> = panel.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .filter_map(|b| b["callback_data"].as_str())
        .collect();
    assert!(data.contains(&format!("membertime:{CHAT}:{MEMBER}:mute").as_str()));
    assert!(data.contains(&format!("membertime:{CHAT}:{MEMBER}:ban").as_str()));
    assert!(data.contains(&format!("memberdo:{CHAT}:{MEMBER}:kick:0").as_str()));
    // Not someone else's group.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member
        .get(&format!("/api/g/{CHAT}/members/{OTHER}"))
        .await?;
    assert_eq!(status, 403);
    Ok(())
}

#[tokio::test]
async fn an_action_from_the_page_is_proposed_confirmed_queued_and_logged_as_the_webs() -> Result<()>
{
    let (e, api) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let click = request();
    let (status, item) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{MEMBER}/action"),
            json!({"kind":"mute","seconds":3600,"request":click}),
        )
        .await?;
    assert_eq!(status, 200, "{item}");
    assert_eq!(item["state"], "pending");
    assert_eq!(item["kind"], "mute");
    assert_eq!(item["seconds"], 3600);
    assert_eq!(item["settled"], true);
    assert!(member_jobs(&e).await?.is_empty());
    // The same click again is the same record.
    let (_, again) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{MEMBER}/action"),
            json!({"kind":"mute","seconds":3600,"request":click}),
        )
        .await?;
    assert_eq!(again["id"], item["id"]);
    let id = item["id"].as_str().unwrap();
    // Nobody else confirms it.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member
        .post(&format!("/api/g/{CHAT}/member-actions/{id}"), json!({}))
        .await?;
    assert_eq!(status, 403);
    // Without the page's own header, nothing.
    let refused = reqwest::Client::new()
        .post(format!("{base}/api/g/{CHAT}/member-actions/{id}"))
        .header("cookie", &owner.cookie)
        .json(&json!({}))
        .send()
        .await?;
    assert_eq!(refused.status().as_u16(), 403);
    let (status, done) = owner
        .post(&format!("/api/g/{CHAT}/member-actions/{id}"), json!({}))
        .await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["state"], "confirmed");
    assert_eq!(done["jobs"][0]["state"], "pending");
    assert_eq!(done["settled"], false);
    // Queued as the member panel queues it, with its entry as the web's.
    let jobs = member_jobs(&e).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, format!("member:{id}:0000"));
    let body: Value = serde_json::from_str(&jobs[0].1)?;
    assert_eq!(body["method"], "restrictChatMember");
    assert_eq!(body["body"]["_moderation_log"]["source"], "web");
    assert_eq!(body["body"]["_moderation_log"]["seconds"], 3600);
    let audit: String = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action='member_action_confirmed'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(serde_json::from_str::<Value>(&audit)?["source"], "web");
    // The job runner checks it again and sends it.
    run_jobs(&e).await?;
    let sent = api.mutations();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "restrictChatMember");
    assert!(sent[0].1.get("_moderation_log").is_none());
    let (_, status_now) = owner
        .get(&format!("/api/g/{CHAT}/member-actions/{id}"))
        .await?;
    assert_eq!(status_now["jobs"][0]["state"], "done");
    assert_eq!(status_now["settled"], true);
    // On record as the web's.
    let (_, log) = owner
        .get(&format!("/api/g/{CHAT}/modlog?sources=web"))
        .await?;
    assert_eq!(log["total"], 1, "{log}");
    assert_eq!(log["rows"][0]["action"], "mute");
    assert_eq!(log["rows"][0]["source"], "web");
    assert_eq!(log["rows"][0]["seconds"], 3600);
    assert_eq!(log["rows"][0]["actor"]["id"], OWNER);
    assert_eq!(log["rows"][0]["target"]["id"], MEMBER);
    // 我的操作紀錄 lists it.
    let (_, mine) = owner.get(&format!("/api/g/{CHAT}/member-actions")).await?;
    assert_eq!(mine["total"], 1);
    assert_eq!(mine["rows"][0]["id"], id);
    // Someone else cannot read it.
    let (status, _) = member
        .get(&format!("/api/g/{CHAT}/member-actions/{id}"))
        .await?;
    assert_ne!(status, 200);
    Ok(())
}

#[tokio::test]
async fn the_member_menu_still_logs_its_actions_as_the_menus() -> Result<()> {
    let (e, _) = setup().await?;
    let at = now();
    let item = actions::propose(&e, CHAT, OWNER, MEMBER, "kick", 0, "cb-1", at).await?;
    actions::confirm(&e, &item.id, OWNER, false, at).await?;
    let jobs = member_jobs(&e).await?;
    assert_eq!(jobs.len(), 2);
    for (_, body) in &jobs {
        let body: Value = serde_json::from_str(body)?;
        assert!(body["body"].get("_moderation_log").is_none());
    }
    run_jobs(&e).await?;
    let (records, _) = modlog::page(&e.db, &e.scope(CHAT), None, 0, now()).await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].entry.source, "menu");
    assert_eq!(records[0].entry.action, "kick");
    Ok(())
}

#[tokio::test]
async fn a_cancelled_or_refused_action_queues_nothing() -> Result<()> {
    let (e, _) = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (_, item) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{MEMBER}/action"),
            json!({"kind":"ban","seconds":0,"request":request()}),
        )
        .await?;
    let id = item["id"].as_str().unwrap();
    let (status, cancelled) = owner
        .post(
            &format!("/api/g/{CHAT}/member-actions/{id}"),
            json!({"cancel":true}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(cancelled["state"], "cancelled");
    assert!(member_jobs(&e).await?.is_empty());
    // The bot's own refusals, in its words.
    let (status, refused) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{ADMIN}/action"),
            json!({"kind":"ban","seconds":0,"request":request()}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["error"], "invalid");
    assert!(
        refused["message"].as_str().unwrap().contains("管理員"),
        "{refused}"
    );
    let (status, _) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{MEMBER}/action"),
            json!({"kind":"mute","seconds":5,"request":request()}),
        )
        .await?;
    assert_eq!(status, 400);
    let (status, _) = owner
        .post(
            &format!("/api/g/{CHAT}/members/{MEMBER}/action"),
            json!({"kind":"mute","seconds":300,"request":"not-a-click"}),
        )
        .await?;
    assert_eq!(status, 400);
    Ok(())
}

#[tokio::test]
async fn the_records_narrow_by_member_action_source_and_time() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let at = now();
    let entries = [
        ("a", Entry::new(OWNER, MEMBER, "warn", "reply"), at - 50),
        (
            "b",
            Entry::new(0, OTHER, "mute", "spam").lasting(600),
            at - 40,
        ),
        ("c", Entry::new(OWNER, OTHER, "ban", "command"), at - 30),
        ("d", Entry::new(0, MEMBER, "ban", "guest"), at - 20),
        ("e", Entry::new(OWNER, MEMBER, "unban", "web"), at - 10),
        (
            "f",
            Entry::new(OWNER, 9, "ban", "menu").lasting(60),
            at - 3600,
        ),
    ];
    for (id, entry, when) in &entries {
        modlog::record(&e.db, &scope, id, entry, *when).await?;
    }
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (_, all) = owner.get(&format!("/api/g/{CHAT}/modlog")).await?;
    assert_eq!(all["total"], 6);
    assert_eq!(all["rows"][0]["action"], "unban");
    assert_eq!(all["rows"][1]["automatic"], true);
    assert_eq!(all["rows"][1]["actor"], Value::Null);
    let (_, bans) = owner
        .get(&format!("/api/g/{CHAT}/modlog?actions=ban,unban"))
        .await?;
    assert_eq!(bans["total"], 4);
    let (_, rules) = owner
        .get(&format!("/api/g/{CHAT}/modlog?sources=spam,guest"))
        .await?;
    assert_eq!(rules["total"], 2);
    let (_, mine) = owner
        .get(&format!("/api/g/{CHAT}/modlog?member=%40xiaoming"))
        .await?;
    assert_eq!(mine["total"], 3);
    assert_eq!(mine["member"]["id"], MEMBER);
    let (_, recent) = owner
        .get(&format!(
            "/api/g/{CHAT}/modlog?since={}&until={}",
            at - 45,
            at - 15
        ))
        .await?;
    assert_eq!(recent["total"], 3);
    let (_, paged) = owner
        .get(&format!("/api/g/{CHAT}/modlog?size=2&page=9"))
        .await?;
    // Past the last page: the last page left.
    assert_eq!(paged["page"], 2);
    assert_eq!(paged["rows"].as_array().unwrap().len(), 2);
    let (status, _) = owner
        .get(&format!("/api/g/{CHAT}/modlog?actions=delete"))
        .await?;
    assert_eq!(status, 400);
    let (status, refused) = owner
        .get(&format!("/api/g/{CHAT}/modlog?member=%40nobody_here"))
        .await?;
    assert_eq!(status, 400);
    assert!(refused["message"].as_str().unwrap().contains("@"));
    // 封禁中: the latest ban, unban or kick of each is a ban that lasts.
    let (_, banned) = owner.get(&format!("/api/g/{CHAT}/member-bans")).await?;
    assert_eq!(banned["total"], 1, "{banned}");
    assert_eq!(banned["rows"][0]["target"]["id"], OTHER);
    // The panel's own pages are as before.
    let (records, total) = modlog::page(&e.db, &scope, Some(MEMBER), 0, at).await?;
    assert_eq!(total, 3);
    assert_eq!(records[0].entry.action, "unban");
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member.get(&format!("/api/g/{CHAT}/modlog")).await?;
    assert_eq!(status, 403);
    Ok(())
}

#[tokio::test]
async fn warnings_are_listed_and_one_is_taken_back_once_per_click() -> Result<()> {
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let at = now();
    use gouer::moderation::warnings;
    // Two warnings for MEMBER, one for OTHER, one long lapsed for OTHER.
    for (user, message, actor, source, when) in [
        (MEMBER, 11, OWNER, "reply", at - 100),
        (MEMBER, 12, 0, "spam", at - 50),
        (OTHER, 13, OWNER, "reply", at - 40 * 86400),
        (OTHER, 14, OWNER, "reply", at - 10),
    ] {
        sqlx::query(&e.db.sql("INSERT INTO warning_events (tenant,chat_id,user_id,message_id,weight,source,actor,created_at) VALUES (?,?,?,?,1,?,?,?)"))
            .bind(&e.tenant).bind(CHAT).bind(user).bind(message).bind(source).bind(actor).bind(when)
            .execute(&e.db.pool).await?;
    }
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, list) = owner.get(&format!("/api/g/{CHAT}/warnings")).await?;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["total"], 2);
    assert_eq!(list["limit"], 3);
    assert_eq!(list["expire_days"], 30);
    assert_eq!(list["rows"][0]["user"]["id"], OTHER);
    assert_eq!(list["rows"][0]["count"], 1);
    assert_eq!(list["rows"][1]["count"], 2);
    let (_, detail) = owner
        .get(&format!("/api/g/{CHAT}/warnings/{OTHER}"))
        .await?;
    assert_eq!(detail["count"], 1);
    let events = detail["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["counts"], true);
    assert_eq!(events[1]["counts"], false);
    let (_, detail) = owner
        .get(&format!("/api/g/{CHAT}/warnings/{MEMBER}"))
        .await?;
    assert_eq!(detail["events"][0]["source"], "spam");
    assert_eq!(detail["events"][0]["actor"], Value::Null);
    assert_eq!(detail["events"][1]["actor"]["id"], OWNER);
    // 撤銷一次: the newest that counts; the same click again takes no more.
    let click = request();
    let (status, revoked) = owner
        .post(
            &format!("/api/g/{CHAT}/warnings/{MEMBER}/revoke"),
            json!({"request":click}),
        )
        .await?;
    assert_eq!(status, 200, "{revoked}");
    assert_eq!(revoked["revoked"], true);
    assert_eq!(revoked["count"], 1);
    let (_, again) = owner
        .post(
            &format!("/api/g/{CHAT}/warnings/{MEMBER}/revoke"),
            json!({"request":click}),
        )
        .await?;
    assert_eq!(again["count"], 1);
    assert_eq!(warnings::count(&e, &scope, MEMBER).await?, 1);
    let (_, log) = owner
        .get(&format!("/api/g/{CHAT}/modlog?actions=revoke"))
        .await?;
    assert_eq!(log["total"], 1);
    assert_eq!(log["rows"][0]["source"], "web");
    // Nothing to take back: said so.
    let (_, none) = owner
        .post(
            &format!("/api/g/{CHAT}/warnings/9/revoke"),
            json!({"request":request()}),
        )
        .await?;
    assert_eq!(none["revoked"], false);
    // Not for someone who may not operate the bot here.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, _) = member
        .post(
            &format!("/api/g/{CHAT}/warnings/{OTHER}/revoke"),
            json!({"request":request()}),
        )
        .await?;
    assert_eq!(status, 403);
    assert_eq!(warnings::count(&e, &scope, OTHER).await?, 1);
    // The card counts them too.
    let (_, card) = owner
        .get(&format!("/api/g/{CHAT}/members/{MEMBER}"))
        .await?;
    assert_eq!(card["warnings"]["count"], 1);
    Ok(())
}

#[tokio::test]
async fn the_blacklist_tab_shows_this_groups_shared_entries_only() -> Result<()> {
    let (e, _) = setup().await?;
    let at = now();
    // The shared list is every deployment's (one table for all): people of
    // this test's own.
    let ours = 10_000_000 + (uuid::Uuid::new_v4().as_u128() % 1_000_000) as i64;
    let theirs = ours + 1_000_000;
    e.db.save_user(
        &e.tenant,
        &User {
            id: ours,
            first_name: "黑名單".into(),
            ..Default::default()
        },
    )
    .await?;
    for (user, tenant, chat) in [
        (ours, e.tenant.clone(), CHAT),
        (theirs, "elsewhere".to_owned(), -77),
    ] {
        sqlx::query(&e.db.sql("INSERT INTO blacklist (scope,user_id,reason,added_by,created_at,source_tenant,source_chat) VALUES ('shared',?,'reaction_review',?,?,?,?)"))
            .bind(user).bind(OWNER).bind(at).bind(tenant).bind(chat).execute(&e.db.pool).await?;
    }
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, list) = owner
        .get(&format!("/api/g/{CHAT}/member-blacklist"))
        .await?;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["total"], 1);
    assert!(list["shared"].as_i64().unwrap() >= 2);
    assert_eq!(list["rows"][0]["user"]["id"], ours);
    assert_eq!(list["rows"][0]["user"]["name"], "黑名單");
    assert_eq!(list["block"], false);
    Ok(())
}
