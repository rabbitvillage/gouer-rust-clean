//! 網頁後台「D 互動」(1.1 補五十五第二階段, 10-21): the points ledger, the invite
//! link list, the statistics reports and the reaction tests on the page, each
//! through the bot's own functions with the bot's own checks — the proposal
//! and its confirmation by the proposer only, 清空資料, 重置連結 queued as the
//! bot queues it, the CSV, the reports' figures as the bot's text counts
//! them, a reaction test started, proposed against and its record deleted.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        operators,
    },
    dashboard::{self, auth},
    db::Database,
    engagement::{
        points as ledger,
        stats::{self, Report},
    },
    model::User,
    moderation::reaction,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};

const CHAT: i64 = -1001;
const OTHER: i64 = -1002;
const OWNER: i64 = 2;
/// On the 授權名單: a manager in the owner's group.
const MANAGER: i64 = 3;
const MEMBER: i64 = 7;
const FRIEND: i64 = 8;
const AT: i64 = 1_800_000_000;

static SET: Once = Once::new();
fn deployment() {
    SET.call_once(|| {
        unsafe { std::env::set_var("GOUER_OWNER_USERS", OWNER.to_string()) };
        dashboard::set_global(Some(
            dashboard::Config::parse(
                "https://dashboard.example",
                "127.0.0.1:18789",
                "engage-tests",
                false,
                7,
                "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            )
            .unwrap(),
        ));
        dashboard::set_ready(true);
    });
}

#[derive(Default)]
struct Api {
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
            "getChatMember" => match body["user_id"].as_i64() {
                Some(OWNER) => json!({"status":"creator","user":{"id":OWNER}}),
                Some(99) => {
                    json!({"status":"administrator","user":{"id":99},"can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true,"can_manage_chat":true})
                }
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":body["chat_id"],"type":"supergroup","title":"測試群"}),
            "getChatMemberCount" => json!(3),
            "getChatAdministrators" => json!([{"status":"creator","user":{"id":OWNER}}]),
            "getMe" => json!({"id":99,"is_bot":true,"first_name":"示範群管","username":"test_bot"}),
            m if m.starts_with("send") => {
                json!({"message_id":500,"date":AT,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn download(&self, _: &str, _: usize) -> Result<Vec<u8>, ApiError> {
        Ok(vec![])
    }
    async fn upload(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        _: Value,
    ) -> Result<Value, ApiError> {
        Ok(json!({}))
    }
}
async fn setup() -> Result<Engine> {
    deployment();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let e = Engine {
        db,
        api: Arc::new(Api::default()),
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
    e.bind(OTHER, OWNER).await?;
    operators::add(&e.db, &e.tenant, MANAGER, OWNER, AT).await?;
    for (id, first, username) in [
        (OWNER, "業主", "boss"),
        (MANAGER, "管理", "keeper"),
        (MEMBER, "成員", "alice_m"),
        (FRIEND, "朋友", "bob"),
    ] {
        e.db.save_user(
            &e.tenant,
            &serde_json::from_value(json!({"id":id,"first_name":first,"username":username}))?,
        )
        .await?;
    }
    Ok(e)
}
async fn points_on(e: &Engine, on: bool) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "points",
        &ledger::Settings {
            enabled: on,
            ..ledger::Settings::default()
        },
    )
    .await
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
        let token = auth::open(&e.db, &e.tenant, user, "link", "", 7, gouer::db::now()).await?;
        Ok(Self {
            base: base.to_owned(),
            cookie: format!("gouer_dashboard={token}"),
            client: reqwest::Client::new(),
        })
    }
    async fn get(&self, path: &str) -> Result<(u16, Value)> {
        let response = self
            .client
            .get(format!("{}/api/g/{CHAT}/engage/{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard-lang", "zh-TW")
            .send()
            .await?;
        Ok((response.status().as_u16(), response.json().await?))
    }
    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        let response = self
            .client
            .post(format!("{}/api/g/{CHAT}/engage/{path}", self.base))
            .header("cookie", &self.cookie)
            .header("x-dashboard", "1")
            .header("x-dashboard-lang", "zh-TW")
            .json(&body)
            .send()
            .await?;
        Ok((response.status().as_u16(), response.json().await?))
    }
}
fn click() -> String {
    format!("web:{}", uuid::Uuid::new_v4())
}
async fn audits(e: &Engine, action: &str) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM audit_log WHERE tenant=? AND action=? ORDER BY created_at"),
    )
    .bind(&e.tenant)
    .bind(action)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows
        .iter()
        .map(|b| serde_json::from_str(b).unwrap())
        .collect())
}
async fn jobs(e: &Engine, like: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        &e.db
            .sql("SELECT id,body FROM jobs WHERE tenant=? AND id LIKE ? ORDER BY id"),
    )
    .bind(&e.tenant)
    .bind(like)
    .fetch_all(&e.db.pool)
    .await?)
}

#[tokio::test]
async fn the_ledger_lists_searches_and_adjusts_through_the_bots_confirmation() -> Result<()> {
    let e = setup().await?;
    points_on(&e, true).await?;
    let scope = e.scope(CHAT);
    ledger::adjust(&e.db, &scope, MEMBER, 30, "seed:1", "admin_ui").await?;
    ledger::adjust(&e.db, &scope, FRIEND, 80, "seed:2", "admin_ui").await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;

    // Most first, with the place in the ranking.
    let (status, list) = owner.get("points").await?;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["enabled"], true);
    assert_eq!(list["total"], 2);
    assert_eq!(list["rows"][0]["user"], FRIEND);
    assert_eq!(list["rows"][0]["rank"], 1);
    assert_eq!(list["rows"][1]["name"], "成員");
    assert_eq!(list["rows"][1]["username"], "alice_m");
    // Searched by name (either script), @username or number, ranks kept.
    for query in ["成员", "@alice", "7"] {
        let (_, found) = owner
            .get(&format!("points?q={}", urlencoding(query)))
            .await?;
        assert_eq!(found["total"], 1, "{query}: {found}");
        assert_eq!(found["rows"][0]["user"], MEMBER);
        assert_eq!(found["rows"][0]["rank"], 2);
    }
    let (_, paged) = owner.get("points?size=1&page=1").await?;
    assert_eq!(paged["rows"].as_array().unwrap().len(), 1);
    assert_eq!(paged["rows"][0]["user"], MEMBER);

    // A member as the bot finds them.
    let (_, member) = owner.get(&format!("points/member/{MEMBER}")).await?;
    assert_eq!(member["user"], MEMBER);
    assert_eq!(member["balance"], 30);

    // A proposal first; nothing changes until it is confirmed.
    let request = click();
    let (status, proposed) = owner
        .post(
            "points/propose",
            json!({"user": MEMBER, "delta": 50, "request": request}),
        )
        .await?;
    assert_eq!(status, 200, "{proposed}");
    let adjustment = &proposed["adjustment"];
    assert_eq!(adjustment["state"], "pending");
    assert_eq!(adjustment["before"], 30);
    assert_eq!(ledger::balance(&e.db, &scope, MEMBER).await?, 30);
    // The same click again is the same proposal; another click another one.
    let (_, again) = owner
        .post(
            "points/propose",
            json!({"user": MEMBER, "delta": 50, "request": request}),
        )
        .await?;
    assert_eq!(again["adjustment"]["id"], adjustment["id"]);
    let (_, other) = owner
        .post(
            "points/propose",
            json!({"user": MEMBER, "delta": 50, "request": click()}),
        )
        .await?;
    assert_ne!(other["adjustment"]["id"], adjustment["id"]);
    let id = adjustment["id"].as_str().unwrap();

    // Only its proposer confirms it.
    let manager = Browser::new(&e, &base, MANAGER).await?;
    let (status, refused) = manager
        .post(
            &format!("points/adjustments/{id}"),
            json!({"cancel": false}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["message"], "請由發起確認的管理員操作。");
    // Not through another group's address either.
    assert!(
        e.web_point_decide(OTHER, OWNER, id, false, gouer::db::now())
            .await
            .is_err()
    );
    let (status, done) = owner
        .post(
            &format!("points/adjustments/{id}"),
            json!({"cancel": false}),
        )
        .await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["adjustment"]["state"], "done");
    assert_eq!(done["adjustment"]["result"], 80);
    assert_eq!(ledger::balance(&e.db, &scope, MEMBER).await?, 80);
    // Pressed again: still once.
    owner
        .post(
            &format!("points/adjustments/{id}"),
            json!({"cancel": false}),
        )
        .await?;
    assert_eq!(ledger::balance(&e.db, &scope, MEMBER).await?, 80);
    assert_eq!(audits(&e, "point_adjustment_confirmed").await?.len(), 1);
    // The other one cancelled.
    let other_id = other["adjustment"]["id"].as_str().unwrap();
    let (_, cancelled) = owner
        .post(
            &format!("points/adjustments/{other_id}"),
            json!({"cancel": true}),
        )
        .await?;
    assert_eq!(cancelled["adjustment"]["state"], "cancelled");

    // The group's record: every manager's, newest first, with who proposed.
    manager
        .post(
            "points/propose",
            json!({"user": FRIEND, "delta": -5, "request": click()}),
        )
        .await?;
    let (_, history) = owner.get("points/adjustments").await?;
    assert_eq!(history["total"], 3);
    let rows = history["rows"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["actor"] == MANAGER && r["actor_name"] == "管理" && r["mine"] == false)
    );
    assert!(
        rows.iter()
            .any(|r| r["state"] == "done" && r["mine"] == true)
    );

    // The bot's refusals, in its words: zero, and 積分 off.
    let (status, zero) = owner
        .post(
            "points/propose",
            json!({"user": MEMBER, "delta": 0, "request": click()}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(zero["message"], "積分增減須為非零整數，單次不超過十億點。");
    points_on(&e, false).await?;
    let (status, off) = owner
        .post(
            "points/propose",
            json!({"user": MEMBER, "delta": 5, "request": click()}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(off["message"], "本群尚未開啟積分功能。");

    // Someone who may not operate the bot sees nothing.
    let member = Browser::new(&e, &base, MEMBER).await?;
    let (status, refused) = member.get("points").await?;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["error"], "forbidden");
    // A change only from the page itself.
    let response = reqwest::Client::new()
        .post(format!("{base}/api/g/{CHAT}/engage/points/clear"))
        .header("cookie", &owner.cookie)
        .json(&json!({}))
        .send()
        .await?;
    assert_eq!(response.status().as_u16(), 403);
    Ok(())
}

fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[tokio::test]
async fn clearing_points_from_the_page_is_the_bots_clearing() -> Result<()> {
    let e = setup().await?;
    points_on(&e, true).await?;
    let scope = e.scope(CHAT);
    ledger::adjust(&e.db, &scope, MEMBER, 30, "seed:1", "admin_ui").await?;
    ledger::adjust(&e.db, &scope, FRIEND, 10, "seed:2", "admin_ui").await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, cleared) = owner
        .post("points/clear", json!({"request": click()}))
        .await?;
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["balances"], 2);
    assert_eq!(ledger::balance(&e.db, &scope, MEMBER).await?, 0);
    let record = audits(&e, "points_cleared").await?;
    assert_eq!(record.len(), 1);
    assert_eq!(record[0]["source"], "web");
    assert_eq!(record[0]["balances"], 2);
    // Another group's points stay.
    ledger::adjust(&e.db, &e.scope(OTHER), MEMBER, 9, "seed:3", "admin_ui").await?;
    owner
        .post("points/clear", json!({"request": click()}))
        .await?;
    assert_eq!(ledger::balance(&e.db, &e.scope(OTHER), MEMBER).await?, 9);
    Ok(())
}

async fn invited(e: &Engine, member: i64, inviter: i64, cycle: &str) -> Result<()> {
    sqlx::query(&e.db.sql("INSERT INTO member_events (tenant,chat_id,user_id,cycle,kind,at,inviter,counted) VALUES (?,?,?,?,'join',?,?,1)"))
        .bind(&e.tenant).bind(CHAT).bind(member).bind(cycle).bind(AT).bind(inviter)
        .execute(&e.db.pool).await?;
    Ok(())
}

#[tokio::test]
async fn the_invite_list_counts_exports_resets_and_clears() -> Result<()> {
    let e = setup().await?;
    let scope = e.scope(CHAT);
    sqlx::query(&e.db.sql("INSERT INTO invite_links (tenant,chat_id,user_id,link,created_at,expires_at,member_limit) VALUES (?,?,?,?,?,?,?)"))
        .bind(&e.tenant).bind(CHAT).bind(MEMBER).bind("https://t.me/+member").bind(AT).bind(0).bind(0)
        .execute(&e.db.pool).await?;
    sqlx::query(&e.db.sql("INSERT INTO invite_links (tenant,chat_id,user_id,link,created_at,expires_at,member_limit) VALUES (?,?,?,?,?,?,?)"))
        .bind(&e.tenant).bind(CHAT).bind(MANAGER).bind("https://t.me/+keeper").bind(1_700_000_000).bind(1_700_000_100).bind(5)
        .execute(&e.db.pool).await?;
    invited(&e, 101, MEMBER, "c1").await?;
    invited(&e, 102, MEMBER, "c2").await?;
    // An inviter whose link is gone still counts.
    invited(&e, 103, FRIEND, "c3").await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;

    let (status, list) = owner.get("invites").await?;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["links"], 2);
    assert_eq!(list["invited"], 3);
    assert_eq!(list["total"], 3);
    assert_eq!(list["rows"][0]["user"], MEMBER);
    assert_eq!(list["rows"][0]["invites"], 2);
    assert_eq!(list["rows"][0]["link"], "https://t.me/+member");
    assert_eq!(list["rows"][0]["expired"], false);
    let keeper = list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["user"] == MANAGER)
        .unwrap();
    assert_eq!(keeper["expired"], true);
    assert_eq!(keeper["member_limit"], 5);
    let friend = list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["user"] == FRIEND)
        .unwrap();
    assert_eq!(friend["link"], Value::Null);
    let (_, found) = owner.get("invites?q=bob").await?;
    assert_eq!(found["total"], 1);
    assert_eq!(found["rows"][0]["user"], FRIEND);

    // The CSV, as the bot sends it, and the download on record.
    let (status, export) = owner.post("invites/export", json!({})).await?;
    assert_eq!(status, 200, "{export}");
    let csv = export["csv"].as_str().unwrap();
    assert!(csv.starts_with('\u{feff}'));
    assert!(csv.contains("inviter_id,name,username,invites"));
    assert!(csv.contains(&format!("{MEMBER},\"成員\",alice_m,2")));
    assert_eq!(export["rows"], 2);
    assert_eq!(export["filename"], "invites-1001.csv");
    assert_eq!(audits(&e, "invite_exported").await?[0]["source"], "web");

    // 重置連結: the links forgotten, each one's revoking queued once.
    let request = click();
    let (status, reset) = owner
        .post("invites/reset", json!({"request": request}))
        .await?;
    assert_eq!(status, 200, "{reset}");
    assert_eq!(reset["links"], 2);
    assert_eq!(reset["queued"], true);
    let queued = jobs(&e, &format!("{}:web:invrevoke:%", e.tenant)).await?;
    assert_eq!(queued.len(), 2);
    assert!(queued[0].1.contains("revokeChatInviteLink"));
    let (_, again) = owner
        .post("invites/reset", json!({"request": request}))
        .await?;
    assert_eq!(again["links"], 0);
    assert_eq!(
        jobs(&e, &format!("{}:web:invrevoke:%", e.tenant))
            .await?
            .len(),
        2
    );
    assert_eq!(audits(&e, "invite_links_reset").await?[0]["source"], "web");
    // The counts stay until 清空資料.
    let (_, after) = owner.get("invites").await?;
    assert_eq!(after["links"], 0);
    assert_eq!(after["invited"], 3);
    let (status, _) = owner.post("invites/clear", json!({})).await?;
    assert_eq!(status, 200);
    let (_, cleared) = owner.get("invites").await?;
    assert_eq!(cleared["invited"], 0);
    assert_eq!(cleared["total"], 0);
    assert_eq!(audits(&e, "invite_cleared").await?[0]["source"], "web");
    let _ = scope;
    Ok(())
}

#[tokio::test]
async fn the_reports_count_what_the_bots_text_counts() -> Result<()> {
    let e = setup().await?;
    let now = gouer::db::now();
    for (i, user) in [MEMBER, MEMBER, MEMBER, FRIEND].into_iter().enumerate() {
        sqlx::query(&e.db.sql("INSERT INTO message_history (tenant,chat_id,user_id,message_id,sent_at) VALUES (?,?,?,?,?)"))
            .bind(&e.tenant).bind(CHAT).bind(user).bind(i as i64 + 1).bind(now - 5)
            .execute(&e.db.pool).await?;
    }
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;
    let (status, index) = owner.get("stats").await?;
    assert_eq!(status, 200, "{index}");
    assert_eq!(
        index["reports"].as_array().unwrap().len(),
        Report::ALL.len()
    );
    assert_eq!(index["reports"][0]["name"], "今日發言排名");
    let (status, today) = owner.get("stats/sd").await?;
    assert_eq!(status, 200, "{today}");
    assert_eq!(today["ranking"][0]["user"], MEMBER);
    assert_eq!(today["ranking"][0]["count"], 3);
    assert_eq!(today["ranking"][1]["name"], "朋友");
    assert_eq!(today["total"], 4);
    let (_, week) = owner.get("stats/sx").await?;
    assert_eq!(week["days"].as_array().unwrap().len(), 7);
    assert_eq!(week["days"][6]["count"], 4);
    assert_eq!(week["total"], 4);
    // The bot's text says the same.
    let text = e
        .stats_report(CHAT, Report::SpeechToday, "zh-TW", now)
        .await?;
    assert!(text.contains("🥇 成員 — 3 條"), "{text}");
    assert!(text.contains("合計: 4 條"), "{text}");
    let data = stats::report_data(&e.db, &e.scope(CHAT), 99, Report::SpeechDays, now).await?;
    let text = e
        .stats_report(CHAT, Report::SpeechDays, "zh-TW", now)
        .await?;
    assert!(
        text.contains(&format!("{}: 4 條", data.days[6].label)),
        "{text}"
    );
    assert!(text.contains("7日合計: 4 條"), "{text}");
    let (status, _) = owner.get("stats/zz").await?;
    assert_eq!(status, 404);
    Ok(())
}

fn person(id: i64) -> User {
    serde_json::from_value(json!({"id": id, "first_name": "成員"})).unwrap()
}

#[tokio::test]
async fn a_reaction_test_starts_from_the_page_and_only_its_proposer_acts() -> Result<()> {
    let e = setup().await?;
    let base = serve(&e).await;
    let owner = Browser::new(&e, &base, OWNER).await?;

    // A click without its own id is refused before anything is asked.
    let (status, refused) = owner.post("reaction", json!({"request": ""})).await?;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["message"], "無效的選項。");
    assert!(reaction::list(&e.db, &e.scope(CHAT), 0).await?.is_empty());

    // Started from the page: queued, once per click, one at a time.
    let request = click();
    let (status, started) = owner.post("reaction", json!({"request": request})).await?;
    assert_eq!(status, 200, "{started}");
    assert_eq!(started["queued"], true);
    assert_eq!(started["test"]["state"], "queued");
    let id = started["test"]["id"].as_str().unwrap().to_owned();
    assert_eq!(jobs(&e, &format!("rx-publish:{id}")).await?.len(), 1);
    let (_, same) = owner.post("reaction", json!({"request": request})).await?;
    assert_eq!(same["test"]["id"], id.as_str());
    let (status, busy) = owner.post("reaction", json!({"request": click()})).await?;
    assert_eq!(status, 400);
    assert_eq!(busy["message"], "本群已有尚未結束的反應測試。");
    let (_, list) = owner.get("reaction").await?;
    assert_eq!(list["total"], 1);
    assert_eq!(list["rows"][0]["id"], id.as_str());
    assert_eq!(list["rows"][0]["label"], "等待執行");
    assert_eq!(list["open"], true);

    // Published, answered (one suspiciously fast), closed.
    let scope = e.scope(CHAT);
    let mut tx = e.db.pool.begin().await?;
    reaction::activate_tx(&e.db, &mut tx, &scope, &id, 500, AT * 1000).await?;
    tx.commit().await?;
    let test = reaction::get(&e.db, &e.tenant, &id).await?;
    reaction::answer(
        &e.db,
        &e.tenant,
        &id,
        &person(MEMBER),
        CHAT,
        500,
        test.question.correct,
        11,
        AT * 1000 + 300,
        AT,
    )
    .await?;
    reaction::answer(
        &e.db,
        &e.tenant,
        &id,
        &person(FRIEND),
        CHAT,
        500,
        (test.question.correct + 1) % 6,
        12,
        AT * 1000 + 4_000,
        AT,
    )
    .await?;
    assert!(reaction::close(&e.db, &e.tenant, &id, AT + 31).await?);

    let (status, record) = owner.get(&format!("reaction/{id}")).await?;
    assert_eq!(status, 200, "{record}");
    assert_eq!(record["state"], "closed");
    assert_eq!(record["summary"]["answers"], 2);
    assert_eq!(record["summary"]["suspects"], 1);
    assert_eq!(record["answers"][0]["user"], MEMBER);
    assert_eq!(record["answers"][0]["suspect"], true);
    assert_eq!(record["answers"][1]["correct"], false);
    assert_eq!(record["proposable"], true);
    // Not through another group's address.
    assert!(e.web_reaction(OTHER, OWNER, &id, "zh-TW").await.is_err());

    // A proposal lists the suspects; only its proposer confirms it.
    let (status, proposed) = owner
        .post(
            &format!("reaction/{id}/propose"),
            json!({"kind": "ban", "target": "all", "request": click()}),
        )
        .await?;
    assert_eq!(status, 200, "{proposed}");
    let proposal = &proposed["proposal"];
    assert_eq!(proposal["targets"][0]["user"], MEMBER);
    assert_eq!(proposal["targets"].as_array().unwrap().len(), 1);
    let action = proposal["id"].as_str().unwrap().to_owned();
    let manager = Browser::new(&e, &base, MANAGER).await?;
    let (status, refused) = manager
        .post(
            &format!("reaction/actions/{action}"),
            json!({"cancel": false}),
        )
        .await?;
    assert_eq!(status, 400);
    assert_eq!(refused["message"], "請由發起確認的管理員操作。");
    let (status, refused) = manager.get(&format!("reaction/actions/{action}")).await?;
    assert_eq!(status, 400, "{refused}");
    // Deleting waits for the proposal.
    let (status, waiting) = owner
        .post(&format!("reaction/{id}/delete"), json!({}))
        .await?;
    assert_eq!(status, 400);
    assert_eq!(
        waiting["message"],
        "這筆測試還有處置在進行中，處理完再刪除。"
    );

    let (status, confirmed) = owner
        .post(
            &format!("reaction/actions/{action}"),
            json!({"cancel": false}),
        )
        .await?;
    assert_eq!(status, 200, "{confirmed}");
    assert_eq!(confirmed["queued"], true);
    assert_eq!(confirmed["status"]["state"], "confirmed");
    assert_eq!(confirmed["status"]["targets"][0]["user"], MEMBER);
    // 處理狀態 counted as the bot's panel counts them, in its words.
    assert_eq!(
        confirmed["status"]["counts"],
        json!([{"state": "pending", "label": "等待執行", "count": 1}])
    );
    assert_eq!(confirmed["status"]["finished"], false);
    let bans = jobs(&e, &format!("rx-action:{action}:%")).await?;
    assert_eq!(bans.len(), 1);
    assert!(bans[0].1.contains("banChatMember"));
    assert_eq!(audits(&e, "reaction_confirmed").await?.len(), 1);
    let (_, record) = owner.get(&format!("reaction/{id}")).await?;
    assert_eq!(record["actions"][0]["id"], action.as_str());
    assert_eq!(record["actions"][0]["open"], false);

    // Once the ban is done, the record goes (soft) and leaves the list.
    sqlx::query(
        &e.db
            .sql("UPDATE jobs SET state='done' WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("rx-action:{action}:%"))
    .execute(&e.db.pool)
    .await?;
    let (status, done) = owner.get(&format!("reaction/actions/{action}")).await?;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        done["counts"],
        json!([{"state": "done", "label": "完成", "count": 1}])
    );
    assert_eq!(done["finished"], true);
    assert_eq!(done["targets"][0]["label"], "完成");
    let (status, deleted) = owner
        .post(&format!("reaction/{id}/delete"), json!({}))
        .await?;
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(reaction::get(&e.db, &e.tenant, &id).await?.state, "removed");
    let (_, list) = owner.get("reaction").await?;
    assert_eq!(list["rows"].as_array().unwrap().len(), 0);
    let (status, _) = owner.get(&format!("reaction/{id}")).await?;
    assert_eq!(status, 400);
    Ok(())
}

#[test]
fn the_page_module_draws_the_areas_pages() {
    let module = include_str!("../assets/dashboard/pages/engage.js");
    for page in ["'points-ledger'", "'invite-links'", "stats:", "reaction:"] {
        assert!(module.contains(page), "{page}");
    }
    let style = include_str!("../assets/dashboard/pages/engage.css");
    assert!(!style.contains("style="));
    assert!(!module.contains("style="));
}
