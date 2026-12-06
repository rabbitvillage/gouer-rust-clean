//! 邀請抽獎 (lottery 1.1, the owner's requirement confirmed 09-29/09-30): a
//! lottery nobody enters. During the contest members bring people in through
//! their own /link; at the deadline the ones with the most successful invites
//! win (a ranking, not a random draw). A successful invite is a newcomer's
//! first join of this group through the member's link (邀請連結's anti-cheat
//! rule) who has not left by the deadline.
use anyhow::{Result, bail};
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor::error_text,
        engine::Engine,
    },
    content::library,
    db::Database,
    engagement::{
        invites,
        lottery::{self, Kind, Lottery},
    },
    model::{Effect, Update},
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
const BOT: i64 = 99;
const ALICE: i64 = 42;
const BOB: i64 = 43;
const CAROL: i64 = 44;
const DAVE: i64 = 45;
const ERIN: i64 = 46;
const FRANK: i64 = 47;
/// Not in the group.
const OUTSIDER: i64 = 70;
/// An administrator the owner did not authorize.
const PLAIN_ADMIN: i64 = 81;
/// Anonymous administrators post as this service account.
const ANONYMOUS: i64 = 1_087_968_824;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    sequence: AtomicI64,
    /// The bot's member record in place of the default one.
    bot: Mutex<Option<Value>>,
}
impl Api {
    /// The messages sent to `chat`.
    fn sent(&self, chat: i64) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, b)| m == "sendMessage" && b["chat_id"].as_i64() == Some(chat))
            .map(|(_, b)| b.clone())
            .collect()
    }
    /// The group's messages that carry `heading`.
    fn results(&self, heading: &str) -> String {
        self.sent(CHAT)
            .iter()
            .filter_map(|b| b["text"].as_str())
            .filter(|t| t.contains(heading))
            .collect::<Vec<_>>()
            .join("\n")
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
                Some(BOT) => self.bot.lock().unwrap().clone().unwrap_or_else(|| {
                    json!({"status":"administrator","user":{"id":BOT},
                    "can_delete_messages":true,"can_restrict_members":true,
                    "can_invite_users":true,"can_pin_messages":true})
                }),
                Some(OUTSIDER) => json!({"status":"left","user":{"id":OUTSIDER}}),
                Some(PLAIN_ADMIN) => json!({"status":"administrator","user":{"id":PLAIN_ADMIN}}),
                _ => json!({"status":"member","user":{"id":body["user_id"]}}),
            },
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"測試群",
                "permissions":{"can_send_messages":true}}),
            "createChatInviteLink" => json!({
                "invite_link": format!("https://t.me/+{}", body["name"].as_str().unwrap_or("x")),
                "creator": {"id":BOT,"is_bot":true,"first_name":"B"},
                "name": body["name"], "creates_join_request": false,
                "is_primary": false, "is_revoked": false}),
            "sendMessage" => {
                json!({"message_id":900 + self.sequence.fetch_add(1, Ordering::SeqCst),
                "date":AT,"chat":{"id":body["chat_id"]}})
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
        bot_id: BOT,
        username: "test_bot".into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(CHAT, OWNER).await?;
    // The owner reads Simplified Chinese.
    let owner: gouer::model::User =
        serde_json::from_value(json!({"id":OWNER,"is_bot":false,"first_name":"O"}))?;
    e.db.save_user(&e.tenant, &owner).await?;
    e.db.set_preferences(&e.tenant, OWNER, "zh-CN", "Asia/Shanghai")
        .await?;
    api.calls.lock().unwrap().clear();
    Ok((e, api))
}
/// Update ids only grow, as the platform's do.
fn next() -> i64 {
    static UPDATES: AtomicI64 = AtomicI64::new(1);
    UPDATES.fetch_add(1, Ordering::SeqCst)
}
fn user(id: i64, first: &str) -> Value {
    json!({"id":id,"is_bot":false,"first_name":first})
}
/// A member update: `who` goes from `old` to `new`, optionally through a link.
fn member_change(who: Value, old: &str, new: &str, date: i64, link: Option<&str>) -> Update {
    let mut change = json!({
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":who.clone(),"date":date,
        "old_chat_member":{"status":old,"user":who.clone()},
        "new_chat_member":{"status":new,"user":who}});
    if let Some(link) = link {
        change["invite_link"] = json!({"invite_link":link,"name":"x","creates_join_request":false,
            "is_primary":false,"is_revoked":false,"creator":{"id":BOT,"is_bot":true,"first_name":"B"}});
    }
    serde_json::from_value(json!({"update_id":next(),"chat_member":change})).unwrap()
}
fn post(from: Value, text: &str, date: i64) -> Update {
    let id = next();
    serde_json::from_value(
        json!({"update_id":id,"message":{"message_id":id,"date":date,
        "chat":{"id":CHAT,"type":"supergroup","title":"測試群"},"from":from,"text":text}}),
    )
    .unwrap()
}
/// The owner's click in the private editor.
fn click(data: &str) -> Update {
    let id = next();
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("cb{id}"),"from":{"id":OWNER,"first_name":"O"},"data":data,
        "message":{"message_id":11,"date":AT,"chat":{"id":OWNER,"type":"private"},
        "from":{"id":BOT,"is_bot":true},"text":"menu"}}}))
    .unwrap()
}
/// A member's click under a message in the group.
fn tap(member: i64, data: &str) -> Update {
    let id = next();
    serde_json::from_value(json!({"update_id":id,"callback_query":{
        "id":format!("tap{id}"),"from":{"id":member,"first_name":"M"},"data":data,
        "message":{"message_id":900,"date":AT,"chat":{"id":CHAT,"type":"supergroup","title":"測試群"},
        "from":{"id":BOT,"is_bot":true},"text":"announcement"}}}))
    .unwrap()
}
/// `from` writes to the bot in private.
fn private(from: i64, text: &str) -> Update {
    let id = next();
    let length = text.split_whitespace().next().unwrap_or("").chars().count();
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":from,"type":"private"},"from":user(from, "M"),"text":text,
        "entities":[{"type":"bot_command","offset":0,"length":length}]}}))
    .unwrap()
}
/// The last page among `effects`: its text and its buttons.
fn page(effects: &[Effect]) -> (String, String) {
    let page = effects
        .iter()
        .rev()
        .find(|x| x.body.get("reply_markup").is_some())
        .expect("a page");
    (
        page.body["text"].as_str().unwrap_or_default().to_owned(),
        page.body["reply_markup"].to_string(),
    )
}
/// The callback of the button labelled `text`.
fn button(effects: &[Effect], text: &str) -> Option<String> {
    effects
        .iter()
        .flat_map(|e| {
            e.body["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|row| row.as_array().into_iter().flatten())
        .find(|b| b["text"] == text)
        .and_then(|b| b["callback_data"].as_str().map(str::to_owned))
}
async fn enable(e: &Engine) -> Result<()> {
    e.db.put_settings(&e.scope(CHAT), "invite", &json!({"enabled":true}))
        .await
}
/// `member` sends /link before the contest: their personal link.
async fn link(e: &Engine, member: i64) -> Result<String> {
    e.handle(&post(user(member, "Member"), "/link", AT - 1000), AT - 1000)
        .await?;
    Ok(format!("https://t.me/+u{member}"))
}
/// A newcomer joins, through `link` when given.
async fn arrive(e: &Engine, newcomer: i64, at: i64, link: Option<&str>) -> Result<()> {
    e.handle(
        &member_change(user(newcomer, "New"), "left", "member", at, link),
        at,
    )
    .await?;
    Ok(())
}
async fn leave(e: &Engine, newcomer: i64, at: i64) -> Result<()> {
    e.handle(
        &member_change(user(newcomer, "New"), "member", "left", at, None),
        at,
    )
    .await?;
    Ok(())
}
fn contest(winners: usize, closes_at: i64, language: &str) -> Lottery {
    Lottery {
        title: "拉新活动".into(),
        prizes: vec!["100U".into()],
        kind: Kind::Invite,
        winners,
        closes_at,
        language: language.into(),
        timezone: "Asia/Shanghai".into(),
        ..Default::default()
    }
}
/// Runs every job due at `at` (the scheduled draw among them).
async fn pump(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..200 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    bail!("job queue did not become idle")
}

#[tokio::test]
async fn publishing_needs_a_deadline_and_turns_invite_links_on() -> Result<()> {
    let (e, api) = setup().await?;
    let draft = library::create(&e.db, &e.scope(CHAT), "lot", OWNER, "draft", AT).await?;
    // 邀請 is one of the editor's lottery types, labelled in each language.
    let kinds = format!("ed:{}:{}:kind", draft.id, draft.revision);
    for (language, label) in [("zh-TW", "邀請"), ("en", "Invite"), ("zh-CN", "邀请")] {
        e.db.set_preferences(&e.tenant, OWNER, language, "Asia/Shanghai")
            .await?;
        let menu = e.handle(&click(&kinds), AT).await?;
        assert!(
            menu.iter().all(|m| !m.body.to_string().contains('…')),
            "missing label: {language}"
        );
        let choice = button(&menu, label).expect("the invite choice");
        assert!(choice.ends_with(":kind:invite"), "{choice}");
        if language == "zh-CN" {
            e.handle(&click(&choice), AT).await?;
        }
    }
    let draft = library::get(&e.db, &e.tenant, &draft.id).await?;
    assert_eq!(draft.body["kind"], "invite");
    // No deadline: refused, in the reader's language.
    let refused = library::publish_lottery(&e.db, &draft, OWNER, AT)
        .await
        .unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-CN").as_deref(),
        Some("邀请抽奖需要设置开奖时间（即截止时间）。")
    );
    assert_eq!(
        error_text(&refused, "en").as_deref(),
        Some("An invite contest needs a draw time (its deadline).")
    );
    let mut body = draft.body.clone();
    body["closes_at"] = json!(AT + 3600);
    let draft = library::save(&e.db, &draft, body, "draft", OWNER, AT).await?;
    // 邀請連結 off is no longer refused (09-30, the 业主 found the two steps
    // 「太过于繁琐」): publishing turns it on, when the bot may make links.
    // Without that right, nothing is published and it stays off.
    *api.bot.lock().unwrap() = Some(json!({"status":"administrator","user":{"id":BOT},
        "can_delete_messages":true,"can_restrict_members":true,"can_pin_messages":true}));
    let publish = click(&format!("ed:{}:{}:yes_publish", draft.id, draft.revision));
    assert!(e.handle(&publish, AT).await.is_err());
    assert_eq!(
        library::get(&e.db, &e.tenant, &draft.id).await?.state,
        "draft"
    );
    assert!(lottery::get(&e.db, &e.tenant, &draft.id).await.is_err());
    let invite: invites::Settings = e.db.settings(&e.scope(CHAT), "invite").await?;
    assert!(!invite.enabled);
    // With it: published from now, drawn at the deadline, links on.
    *api.bot.lock().unwrap() = None;
    e.handle(&publish, AT).await?;
    let invite: invites::Settings = e.db.settings(&e.scope(CHAT), "invite").await?;
    assert!(invite.enabled);
    let (_, published, state) = lottery::get(&e.db, &e.tenant, &draft.id).await?;
    assert_eq!(state, "active");
    assert_eq!(published.kind, Kind::Invite);
    assert_eq!(published.published_at, AT);
    let due: i64 = sqlx::query_scalar(&e.db.sql("SELECT due_at FROM jobs WHERE tenant=? AND id=?"))
        .bind(&e.tenant)
        .bind(format!("lottery-draw:{}", draft.id))
        .fetch_one(&e.db.pool)
        .await?;
    assert_eq!(due, AT + 3600);
    // The announcement's button opens the bot with the member's own link
    // (09-30: the 业主 missed how to get one).
    let body: String =
        sqlx::query_scalar(&e.db.sql("SELECT body FROM jobs WHERE tenant=? AND id=?"))
            .bind(&e.tenant)
            .bind(format!("lottery-publish:{}", draft.id))
            .fetch_one(&e.db.pool)
            .await?;
    let announcement: Value = serde_json::from_str(&body)?;
    let link = &announcement["body"]["reply_markup"]["inline_keyboard"][0][0];
    assert_eq!(link["text"], "🔗 获取我的邀请链接", "{announcement}");
    assert_eq!(
        link["url"],
        format!("https://t.me/test_bot?start=link_{CHAT}")
    );
    assert!(
        announcement["body"]["text"]
            .as_str()
            .unwrap()
            .contains("点下方「获取我的邀请链接」"),
        "{announcement}"
    );
    Ok(())
}

#[tokio::test]
async fn a_new_lottery_asks_its_type_first_and_lists_only_what_that_type_uses() -> Result<()> {
    // 09-30, the 业主: 「这个抽奖……太过于繁琐」, and a general lottery went
    // out where an invite contest was meant.
    let (e, _) = setup().await?;
    let drafts = |e: &Engine| {
        let e = e.clone();
        async move {
            let n: i64 = sqlx::query_scalar(
                &e.db
                    .sql("SELECT COUNT(*) FROM content_library WHERE tenant=? AND kind='lot'"),
            )
            .bind(&e.tenant)
            .fetch_one(&e.db.pool)
            .await?;
            anyhow::Ok(n)
        }
    };
    let menu = e.handle(&click(&format!("new:lot:{CHAT}")), AT).await?;
    let (text, _) = page(&menu);
    assert!(
        text.contains("先选抽奖类型") && text.contains("邀请：成员用自己的邀请链接拉人"),
        "{text}"
    );
    assert_eq!(drafts(&e).await?, 0, "nothing is made before the type");
    let invite = button(&menu, "邀请").expect("the invite type");
    assert_eq!(invite, format!("new:lot:{CHAT}:invite"));
    let (text, buttons) = page(&e.handle(&click(&invite), AT).await?);
    assert!(
        text.contains("邀请抽奖") && text.contains("发布时会自动开启本群的邀请链接"),
        "{text}"
    );
    for shown in [
        "名称",
        "抽奖类型：邀请",
        "奖品",
        "中奖人数",
        "截止时间（开奖）",
    ] {
        assert!(buttons.contains(shown), "{shown}: {buttons}");
    }
    for hidden in [
        "参加所需积分",
        "骰子目标点数",
        "报到关键词",
        "最低合格发言数",
        "必须设置头像",
        "达到人数自动开奖",
    ] {
        assert!(!buttons.contains(hidden), "{hidden}: {buttons}");
    }
    let bodies: Vec<String> = sqlx::query_scalar(
        &e.db
            .sql("SELECT body FROM content_library WHERE tenant=? AND kind='lot'"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    let draft: Value = serde_json::from_str(&bodies[0])?;
    assert_eq!(draft["kind"], "invite");
    assert_eq!(draft["title"], "邀请抽奖");
    // A dice lottery lists its dice value and the entry conditions.
    let (_, buttons) = page(
        &e.handle(&click(&format!("new:lot:{CHAT}:dice")), AT)
            .await?,
    );
    for shown in ["骰子目标点数", "必须设置头像", "开奖时间"] {
        assert!(buttons.contains(shown), "{shown}: {buttons}");
    }
    for hidden in ["参加所需积分", "报到关键词", "截止时间"] {
        assert!(!buttons.contains(hidden), "{hidden}: {buttons}");
    }
    // A type this build does not have is refused, and makes nothing.
    assert!(
        e.handle(&click(&format!("new:lot:{CHAT}:bogus")), AT)
            .await
            .is_err()
    );
    assert_eq!(drafts(&e).await?, 2);
    Ok(())
}

#[tokio::test]
async fn during_the_contest_link_the_editor_and_the_private_button_show_the_count() -> Result<()> {
    // 09-30, the 业主: 「发布抽奖后没有统计邀请」.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    enable(&e).await?;
    let alice = link(&e, ALICE).await?;
    let bob = link(&e, BOB).await?;
    let draft = library::create(&e.db, &scope, "lot", OWNER, "contest", AT).await?;
    let mut body = draft.body.clone();
    body["kind"] = json!("invite");
    body["title"] = json!("拉新活动");
    body["winners"] = json!(3);
    body["closes_at"] = json!(AT + 86_400);
    let draft = library::save(&e.db, &draft, body, "draft", OWNER, AT).await?;
    e.handle(
        &click(&format!("ed:{}:{}:yes_publish", draft.id, draft.revision)),
        AT,
    )
    .await?;
    arrive(&e, 60, AT + 10, Some(&alice)).await?;
    arrive(&e, 61, AT + 20, Some(&alice)).await?;
    arrive(&e, 62, AT + 30, Some(&bob)).await?;
    leave(&e, 62, AT + 40).await?;
    // /link: Alice's count so far in the contest.
    let effects = e
        .handle(&post(user(ALICE, "Alice"), "/link", AT + 50), AT + 50)
        .await?;
    let text = effects
        .iter()
        .filter_map(|x| x.body["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("🎁 拉新活动"), "{text}");
    assert!(
        text.contains("本次活动成功邀请: 2 人") || text.contains("本次活動成功邀請: 2 人"),
        "{text}"
    );
    // The editor's page: the standing so far (Bob's newcomer left), and
    // nothing about entries or refunds.
    let draft = library::get(&e.db, &e.tenant, &draft.id).await?;
    let (text, buttons) = page(
        &e.handle(
            &click(&format!("ed:{}:{}:view", draft.id, draft.revision)),
            AT + 60,
        )
        .await?,
    );
    assert!(
        text.contains("进行中") && text.contains("目前排名") && text.contains("1. Alice — 2 人"),
        "{text}"
    );
    assert!(!text.contains("人参加") && !text.contains("2. "), "{text}");
    assert!(
        buttons.contains("取消活动") && !buttons.contains("退还积分"),
        "{buttons}"
    );
    // The announcement's button: the member's own link, in private.
    let effects = e
        .handle(&private(ALICE, &format!("/start link_{CHAT}")), AT + 70)
        .await?;
    let sent = effects
        .iter()
        .find(|x| x.method == "sendMessage" && x.body["chat_id"] == ALICE)
        .expect("a private answer");
    let text = sent.body["text"].as_str().unwrap();
    assert!(
        text.contains("「測試群」") && text.contains(&alice) && text.contains("🎁 拉新活动"),
        "{text}"
    );
    // Someone outside the group is asked to join first.
    let effects = e
        .handle(&private(OUTSIDER, &format!("/start link_{CHAT}")), AT + 80)
        .await?;
    let text = effects
        .iter()
        .find(|x| x.method == "sendMessage")
        .and_then(|x| x.body["text"].as_str())
        .unwrap_or_default();
    assert!(
        text.contains("请先加入群组") || text.contains("請先加入群組"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn the_most_successful_inviters_of_the_contest_win() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    enable(&e).await?;
    let alice = link(&e, ALICE).await?;
    let bob = link(&e, BOB).await?;
    let carol = link(&e, CAROL).await?;
    let dave = link(&e, DAVE).await?;
    let erin = link(&e, ERIN).await?;
    let frank = link(&e, FRANK).await?;
    // Anonymous administrators share one service account; its link counts
    // for nobody.
    let anonymous = "https://t.me/+anonymous";
    sqlx::query(&e.db.sql(
        "INSERT INTO invite_links (tenant,chat_id,user_id,link,created_at,expires_at,member_limit) VALUES (?,?,?,?,?,0,0)",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(ANONYMOUS)
    .bind(anonymous)
    .bind(AT - 1000)
    .execute(&e.db.pool)
    .await?;
    // Before the contest: Alice's newcomers count for 邀請連結, not here.
    arrive(&e, 499, AT - 400, Some(&alice)).await?;
    arrive(&e, 500, AT - 500, Some(&alice)).await?;
    leave(&e, 500, AT - 100).await?;
    let item = contest(4, AT + 1000, "zh-CN");
    lottery::create(&e.db, &scope, &item, AT).await?;
    // Carol: three (523 leaves only after the deadline).
    for (newcomer, at) in [(521, AT + 50), (522, AT + 60), (523, AT + 70)] {
        arrive(&e, newcomer, at, Some(&carol)).await?;
    }
    // Bob: two, the second at AT+15. 500 coming back through his link was
    // here before: no newcomer.
    arrive(&e, 511, AT + 5, Some(&bob)).await?;
    arrive(&e, 512, AT + 15, Some(&bob)).await?;
    arrive(&e, 500, AT + 40, Some(&bob)).await?;
    // Alice: two of three (503 leaves before the deadline), the second at
    // AT+20, after Bob reached two.
    arrive(&e, 501, AT + 10, Some(&alice)).await?;
    arrive(&e, 502, AT + 20, Some(&alice)).await?;
    arrive(&e, 503, AT + 30, Some(&alice)).await?;
    leave(&e, 503, AT + 500).await?;
    // Dave: one. 532 left and came back (neither visit counts), and a bot is
    // nobody's invite.
    arrive(&e, 531, AT + 80, Some(&dave)).await?;
    arrive(&e, 532, AT + 85, Some(&dave)).await?;
    leave(&e, 532, AT + 90).await?;
    arrive(&e, 532, AT + 95, Some(&dave)).await?;
    e.handle(
        &member_change(
            json!({"id":571,"is_bot":true,"first_name":"SomeBot"}),
            "left",
            "member",
            AT + 110,
            Some(&dave),
        ),
        AT + 110,
    )
    .await?;
    // Frank: one, later than Dave.
    arrive(&e, 581, AT + 140, Some(&frank)).await?;
    // Four through the service account's link, one through no link.
    for newcomer in 561..565 {
        arrive(&e, newcomer, AT + 120, Some(anonymous)).await?;
    }
    arrive(&e, 551, AT + 130, None).await?;
    // After the deadline: Erin's newcomers are too late, and Carol's leaving
    // no longer matters.
    arrive(&e, 541, AT + 1200, Some(&erin)).await?;
    arrive(&e, 542, AT + 1210, Some(&erin)).await?;
    leave(&e, 523, AT + 1500).await?;
    // 邀請連結 itself counts every first join, whenever and however it ended.
    assert_eq!(invites::invited(&e.db, &scope, ALICE).await?, 5);
    // The scheduled draw runs late; the contest still ends at its deadline.
    pump(&e, AT + 2000).await?;
    assert_eq!(lottery::get(&e.db, &e.tenant, &item.id).await?.2, "drawn");
    // Most first; on two each, Bob got there first; Frank is fifth.
    assert_eq!(
        lottery::draw(&e.db, &scope, &item.id, AT + 2001).await?,
        vec![CAROL, BOB, ALICE, DAVE]
    );
    let results = api.results("开奖结果");
    assert!(
        results.contains(
            "拉新活动\n开奖结果（按成功邀请人数）\n\
             1. <a href=\"tg://user?id=44\">44</a> — 邀请 3 人\n\
             2. <a href=\"tg://user?id=43\">43</a> — 邀请 2 人\n\
             3. <a href=\"tg://user?id=42\">42</a> — 邀请 2 人\n\
             4. <a href=\"tg://user?id=45\">45</a> — 邀请 1 人"
        ),
        "{results}"
    );
    assert!(!results.contains("id=47") && !results.contains(&ANONYMOUS.to_string()));
    // Winners are told privately, as in the other lotteries.
    for winner in [CAROL, BOB, ALICE, DAVE] {
        assert_eq!(api.sent(winner).len(), 1, "{winner}");
    }
    assert!(api.sent(FRANK).is_empty() && api.sent(ERIN).is_empty());
    // The group's announcement had no entry button.
    let announced = &api.sent(CHAT)[0];
    assert!(announced["text"].as_str().unwrap().contains("/link"));
    assert!(announced.get("reply_markup").is_none(), "{announced}");
    Ok(())
}

#[tokio::test]
async fn nobody_wins_without_a_successful_invite() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    enable(&e).await?;
    let alice = link(&e, ALICE).await?;
    let item = contest(2, AT + 1000, "zh-CN");
    lottery::create(&e.db, &scope, &item, AT).await?;
    // The only newcomer left before the deadline.
    arrive(&e, 601, AT + 10, Some(&alice)).await?;
    leave(&e, 601, AT + 20).await?;
    pump(&e, AT + 1000).await?;
    assert!(
        lottery::draw(&e.db, &scope, &item.id, AT + 1001)
            .await?
            .is_empty()
    );
    let results = api.results("开奖结果");
    assert!(
        results.contains("开奖结果（按成功邀请人数）\n没有符合条件的参加者。"),
        "{results}"
    );
    assert!(api.sent(ALICE).is_empty());
    Ok(())
}

#[test]
fn the_announcement_explains_the_contest_without_an_entry_button() {
    let mut item = contest(3, AT + 86_400, "zh-CN");
    // Entry settings mean nothing to a contest nobody enters: not shown.
    item.cost = 50;
    item.draw_count = 10;
    item.min_messages = 5;
    item.need_photo = true;
    let effect = item.announcement(CHAT);
    assert!(effect.body.get("reply_markup").is_none());
    assert_eq!(
        effect.body["text"],
        "拉新活动\n1. 100U\n中奖人数：3\n截止时间：2027-01-16 16:00 CST\n\
         🔗 在群组内发送 /link 获取你的专属邀请链接，邀请好友入群。\n\
         📊 截止后统计每位成员在活动期间成功邀请的人数，前 3 名中奖；人数相同时，先达到该人数者优先。\n\
         ✅ 成功邀请：新成员第一次通过你的链接加入本群，且截止前没有退群。\n\
         📈 活动期间发送 /link，可以看到自己目前成功邀请几人。"
    );
    // Published, with the bot's @name: a button opens the bot with the
    // member's own link for the group (a channel copy links the group too).
    let effect = item.announcement_via(-2002, CHAT, "test_bot");
    let link = &effect.body["reply_markup"]["inline_keyboard"][0][0];
    assert_eq!(
        link["url"],
        format!("https://t.me/test_bot?start=link_{CHAT}")
    );
    assert_eq!(effect.body["chat_id"], -2002);
    for (language, deadline, top) in [
        ("zh-TW", "截止時間：2027-01-16 16:00 CST", "前 3 名得獎"),
        ("en", "Deadline：2027-01-16 16:00 CST", "the top 3 win"),
    ] {
        item.language = language.into();
        let effect = item.announcement(CHAT);
        let text = effect.body["text"].as_str().unwrap();
        assert!(
            text.contains(deadline) && text.contains(top) && text.contains("/link"),
            "{text}"
        );
        assert!(!text.contains('…'), "{text}");
        assert!(effect.body.get("reply_markup").is_none());
    }
    // The other kinds keep their entry button.
    for kind in [Kind::General, Kind::Points, Kind::Activity] {
        let other = Lottery {
            kind,
            language: "zh-CN".into(),
            ..Default::default()
        };
        let entry = &other.announcement(CHAT).body["reply_markup"]["inline_keyboard"][0][0];
        assert_eq!(entry["text"], "参加抽奖");
        assert_eq!(entry["callback_data"], format!("lottery:{}", other.id));
    }
}

#[tokio::test]
async fn entering_is_refused_politely_and_cancelling_mentions_no_refund() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    enable(&e).await?;
    let item = contest(1, AT + 1000, "zh-CN");
    lottery::create(&e.db, &scope, &item, AT).await?;
    // A stale or forged entry button: answered before any lookup.
    let refused = e
        .handle(&tap(ALICE, &format!("lottery:{}", item.id)), AT + 1)
        .await
        .unwrap_err();
    assert_eq!(
        error_text(&refused, "zh-CN").as_deref(),
        Some("邀请抽奖不用报名：在群组内发送 /link 获取你的邀请链接。")
    );
    assert_eq!(
        error_text(&refused, "en").as_deref(),
        Some("Invite contests have no sign-up: send /link in the group to get your invite link.")
    );
    assert!(
        !api.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, b)| m == "getChatMember" && b["user_id"] == ALICE)
    );
    assert!(
        lottery::join(
            &e.db,
            &scope,
            &item,
            ALICE,
            &json!({"source":"button"}),
            AT + 1
        )
        .await
        .is_err()
    );
    let entries: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"),
    )
    .bind(&item.id)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(entries, 0);
    // Cancelled: nobody paid to enter, so no refund is mentioned.
    assert!(lottery::cancel(&e.db, &scope, &item.id).await?);
    pump(&e, AT + 2).await?;
    let said: Vec<String> = api
        .sent(CHAT)
        .iter()
        .filter_map(|b| b["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(said, vec!["拉新活动\n活动已取消。".to_owned()]);
    Ok(())
}

#[tokio::test]
async fn results_show_each_winners_invites_in_every_language() -> Result<()> {
    for (language, heading, line) in [
        (
            "zh-TW",
            "開獎結果（依成功邀請人數）",
            "1. <a href=\"tg://user?id=42\">42</a> — 邀請 1 人",
        ),
        (
            "zh-CN",
            "开奖结果（按成功邀请人数）",
            "1. <a href=\"tg://user?id=42\">42</a> — 邀请 1 人",
        ),
        (
            "en",
            "Results (by successful invites)",
            "1. <a href=\"tg://user?id=42\">42</a> — invited 1",
        ),
    ] {
        let (e, api) = setup().await?;
        let scope = e.scope(CHAT);
        enable(&e).await?;
        let alice = link(&e, ALICE).await?;
        let item = contest(3, AT + 1000, language);
        lottery::create(&e.db, &scope, &item, AT).await?;
        arrive(&e, 701, AT + 10, Some(&alice)).await?;
        // 提前開獎: drawn before the deadline, counting up to then.
        assert_eq!(
            lottery::draw(&e.db, &scope, &item.id, AT + 100).await?,
            vec![ALICE]
        );
        pump(&e, AT + 100).await?;
        let results = api.results(heading);
        assert!(results.contains(&format!("{heading}\n{line}")), "{results}");
        assert!(!results.contains('…'), "{results}");
        assert_eq!(api.sent(ALICE).len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn other_lotteries_still_draw_their_entries_at_random() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    let general = Lottery {
        title: "普通抽奖".into(),
        winners: 2,
        language: "zh-CN".into(),
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &general, AT).await?;
    for member in [ALICE, BOB] {
        assert_eq!(
            lottery::join(
                &e.db,
                &scope,
                &general,
                member,
                &json!({"source":"button"}),
                AT + 1
            )
            .await?,
            (true, false)
        );
    }
    let mut winners = lottery::draw(&e.db, &scope, &general.id, AT + 2).await?;
    winners.sort_unstable();
    assert_eq!(winners, vec![ALICE, BOB]);
    pump(&e, AT + 2).await?;
    let results = api.results("开奖结果");
    assert!(
        results.contains("普通抽奖\n开奖结果\n") && !results.contains("邀请"),
        "{results}"
    );
    // Bodies published before 09-30 have no publication time: it reads 0.
    let (_, stored, _) = lottery::get(&e.db, &e.tenant, &general.id).await?;
    assert_eq!(stored.published_at, AT);
    let old: Lottery = serde_json::from_value(json!({"id":"old","title":"舊抽獎"}))?;
    assert_eq!((old.kind, old.published_at), (Kind::General, 0));
    Ok(())
}

/// When the group's message `message` is queued for deletion, if it is.
async fn deleted_at(e: &Engine, message: i64) -> Result<Option<i64>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(&e.db.sql(
        "SELECT body,due_at FROM jobs WHERE tenant=? AND kind='telegram' AND state='pending'",
    ))
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    Ok(rows.into_iter().find_map(|(body, due)| {
        let effect: Value = serde_json::from_str(&body).ok()?;
        (effect["method"] == "deleteMessages" && effect["body"]["message_ids"] == json!([message]))
            .then_some(due)
    }))
}

#[tokio::test]
async fn finished_lotteries_can_be_deleted_from_the_list_and_ones_under_way_cannot() -> Result<()> {
    // 09-30, the user: 「抽奖活动要可以删掉，不要一直累积」— the finished ones.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    enable(&e).await?;
    let draft = library::create(&e.db, &scope, "lot", OWNER, "contest", AT).await?;
    let mut body = draft.body.clone();
    body["kind"] = json!("invite");
    body["title"] = json!("月抽奖");
    body["closes_at"] = json!(AT + 86_400);
    let draft = library::save(&e.db, &draft, body, "draft", OWNER, AT).await?;
    e.handle(
        &click(&format!("ed:{}:{}:yes_publish", draft.id, draft.revision)),
        AT,
    )
    .await?;
    let record = library::get(&e.db, &e.tenant, &draft.id).await?;
    // Under way: said so in the list, and not deletable.
    let (_, buttons) = page(&e.handle(&click(&format!("lib:lot:{CHAT}:0")), AT).await?);
    assert!(buttons.contains("月抽奖 · 进行中"), "{buttons}");
    assert!(!buttons.contains("🗑"), "{buttons}");
    assert!(
        e.handle(
            &click(&format!("ed:{}:{}:yes_archive", record.id, record.revision)),
            AT
        )
        .await
        .is_err()
    );
    // Cancelled: finished, so the list offers 🗑.
    e.handle(
        &click(&format!("ed:{}:{}:yes_cancel", record.id, record.revision)),
        AT + 10,
    )
    .await?;
    let (_, buttons) = page(&e.handle(&click(&format!("lib:lot:{CHAT}:0")), AT).await?);
    assert!(buttons.contains("月抽奖 · 已取消"), "{buttons}");
    let remove = format!("ed:{}:{}:archive", record.id, record.revision);
    assert!(buttons.contains(&remove), "{buttons}");
    let (text, _) = page(&e.handle(&click(&remove), AT).await?);
    assert!(text.contains("确认删除这个已完成的抽奖"), "{text}");
    let (_, buttons) = page(
        &e.handle(
            &click(&format!("ed:{}:{}:yes_archive", record.id, record.revision)),
            AT + 20,
        )
        .await?,
    );
    assert!(!buttons.contains("月抽奖"), "{buttons}");
    // Gone from the list, still on record.
    assert_eq!(
        library::get(&e.db, &e.tenant, &record.id).await?.state,
        "archived"
    );
    let (_, _, state) = lottery::get(&e.db, &e.tenant, &record.id).await?;
    assert_eq!(state, "cancelled");
    let removed: i64 = sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM audit_log WHERE tenant=? AND action='lottery_removed'"),
    )
    .bind(&e.tenant)
    .fetch_one(&e.db.pool)
    .await?;
    assert_eq!(removed, 1);
    Ok(())
}

#[tokio::test]
async fn the_lottery_command_shows_what_is_under_way_and_goes_after_a_minute() -> Result<()> {
    // 09-30, the user: 「需要一个指令可以看当前进行抽奖的状态」, its answer
    // deleted after 1, 5 or 10 minutes; for the people who may use 警告 and
    // 封 (「跟警告封同一个名单，要业主邀请过的人」).
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    let ask = |from: i64, name: &str, at: i64| post(user(from, name), "/lottery", at);
    let answer = |effects: &[Effect]| -> Effect {
        effects
            .iter()
            .find(|x| x.method == "sendMessage")
            .cloned()
            .expect("an answer")
    };
    // A member is not answered; an administrator the owner did not allow is
    // told, briefly.
    assert!(e.handle(&ask(CAROL, "Carol", AT), AT).await?.is_empty());
    let hint = answer(&e.handle(&ask(PLAIN_ADMIN, "Admin", AT), AT).await?);
    let text = hint.body["text"].as_str().unwrap();
    assert!(
        text.contains("处置权限名单") || text.contains("處置權限名單"),
        "{text}"
    );
    assert_eq!(hint.body["_after_send"]["delete_after"], 15);
    // The owner: nothing under way yet, said for a minute, the command too.
    let update = ask(OWNER, "O", AT);
    let command = update.message.as_ref().unwrap().message_id;
    let reply = answer(&e.handle(&update, AT).await?);
    let text = reply.body["text"].as_str().unwrap();
    assert!(
        text.contains("本群目前没有进行中的抽奖") && text.contains("1 分钟后自动删除"),
        "{text}"
    );
    assert_eq!(reply.body["_after_send"]["delete_after"], 60);
    assert_eq!(deleted_at(&e, command).await?, Some(AT + 60));
    // An invite contest and a general lottery under way.
    enable(&e).await?;
    let alice = link(&e, ALICE).await?;
    lottery::create(&e.db, &scope, &contest(3, AT + 86_400, "zh-CN"), AT).await?;
    let general = Lottery {
        title: "群组抽奖".into(),
        closes_at: AT + 3600,
        language: "zh-CN".into(),
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &general, AT).await?;
    lottery::join(&e.db, &scope, &general, BOB, &json!({}), AT + 5).await?;
    arrive(&e, 60, AT + 10, Some(&alice)).await?;
    arrive(&e, 61, AT + 20, Some(&alice)).await?;
    // Someone on the moderator list asks.
    gouer::moderation::moderators::add(&e.db, &scope, DAVE, OWNER, AT).await?;
    e.handle(&post(user(DAVE, "Dave"), "hi", AT + 25), AT + 25)
        .await?;
    e.db.set_preferences(&e.tenant, DAVE, "zh-CN", "Asia/Shanghai")
        .await?;
    let reply = answer(&e.handle(&ask(DAVE, "Dave", AT + 30), AT + 30).await?);
    let text = reply.body["text"].as_str().unwrap();
    assert!(
        text.contains("🎁 <b>群组抽奖</b>（通用）") && text.contains("目前参加: 1 人"),
        "{text}"
    );
    assert!(
        text.contains("🎁 <b>拉新活动</b>（邀请）")
            && text.contains("目前排名")
            && text.contains("1. Member — 2 人"),
        "{text}"
    );
    // A standing for the group, not the asker's own count (that is /link).
    assert!(!text.contains("你目前成功邀请"), "{text}");
    // The one ending first comes first.
    assert!(text.find("群组抽奖").unwrap() < text.find("拉新活动").unwrap());
    // Kept, when the group chose so.
    e.db.put_settings(&scope, "lottery", &json!({"status_delete_after":0}))
        .await?;
    let reply = answer(&e.handle(&ask(OWNER, "O", AT + 40), AT + 40).await?);
    assert!(reply.body.get("_after_send").is_none(), "{reply:?}");
    assert!(!reply.body["text"].as_str().unwrap().contains("自动删除"));
    // In the group's command menu, with an alias.
    assert!(
        gouer::bot::groupcmds::COMMANDS
            .iter()
            .any(|(command, _, alias)| *command == "lottery" && *alias)
    );
    Ok(())
}

#[tokio::test]
async fn the_lottery_command_ranks_the_talkers_of_an_activity_lottery() -> Result<()> {
    // 10-19, the 业主 (a 「每周发言活跃奖励」 under way): 「这个发言抽奖能不能
    // 加上排名 … 不然看不到实际的发言排名」. /lottery lists 活躍抽獎's top
    // talkers since it was published; the draw itself stays random.
    let (e, _) = setup().await?;
    let scope = e.scope(CHAT);
    // Said before the contest: not counted.
    e.handle(&post(user(CAROL, "Carol"), "早", AT - 10), AT - 10)
        .await?;
    let activity = Lottery {
        title: "每周发言活跃奖励".into(),
        kind: Kind::Activity,
        closes_at: AT + 86_400,
        language: "zh-CN".into(),
        ..Default::default()
    };
    lottery::create(&e.db, &scope, &activity, AT).await?;
    for (who, name, n) in [(ALICE, "Alice", 3), (BOB, "Bob", 2)] {
        for i in 0..n {
            let at = AT + 10 + i;
            e.handle(&post(user(who, name), "聊", at), at).await?;
        }
    }
    // Entered or not, every member's messages count.
    lottery::join(&e.db, &scope, &activity, BOB, &json!({}), AT + 20).await?;
    let effects = e
        .handle(&post(user(OWNER, "O"), "/lottery", AT + 30), AT + 30)
        .await?;
    let reply = effects
        .iter()
        .find(|x| x.method == "sendMessage")
        .expect("an answer");
    let text = reply.body["text"].as_str().unwrap();
    assert!(
        text.contains("🎁 <b>每周发言活跃奖励</b>（活跃）")
            && text.contains("目前参加: 1 人")
            && text.contains("目前发言排名（发布至今）："),
        "{text}"
    );
    assert!(text.contains("🥇 Alice — 3 条"), "{text}");
    assert!(text.contains("🥈 Bob — 2 条"), "{text}");
    // The asker's own /lottery is a message too, as /stat_week counts it.
    assert!(text.contains("🥉 O — 1 条"), "{text}");
    assert!(!text.contains("Carol"), "{text}");
    // The participants line still comes first; the standing is under it.
    assert!(text.find("目前参加").unwrap() < text.find("目前发言排名").unwrap());
    Ok(())
}

/// 發言排名抽獎 (10-19, the 业主: 「这个发言抽奖能不能加上排名 … 不然看不到
/// 实际的发言排名」, 乙): nobody enters; from publication to the deadline
/// each member's accepted messages count, and the top talkers win.
fn talk_contest(winners: usize, closes_at: i64) -> Lottery {
    Lottery {
        title: "每周发言活跃奖励".into(),
        prizes: vec!["50U".into()],
        kind: Kind::Talk,
        winners,
        closes_at,
        language: "zh-CN".into(),
        timezone: "Asia/Shanghai".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn the_top_talkers_of_a_talk_contest_win() -> Result<()> {
    let (e, api) = setup().await?;
    let scope = e.scope(CHAT);
    let say = |who: i64, name: &str, at: i64| post(user(who, name), "聊天", at);
    // Before the contest: not counted.
    for i in 0..5 {
        e.handle(&say(CAROL, "Carol", AT - 50 + i), AT - 50 + i)
            .await?;
    }
    let item = talk_contest(3, AT + 1000);
    assert!(
        talk_contest(3, 0).validate().is_err(),
        "a deadline is needed"
    );
    lottery::create(&e.db, &scope, &item, AT).await?;
    // Bob: three, the third at AT+7; Alice: three, the third at AT+12
    // (after Bob reached three).
    for i in 0..3 {
        e.handle(&say(BOB, "Bob", AT + 5 + i), AT + 5 + i).await?;
    }
    for i in 0..3 {
        e.handle(&say(ALICE, "Alice", AT + 10 + i), AT + 10 + i)
            .await?;
    }
    // Carol: one, at AT+20. Dave: two, but the second was not accepted (a
    // message moderation removed): one, reached later than Carol's.
    e.handle(&say(CAROL, "Carol", AT + 20), AT + 20).await?;
    e.handle(&say(DAVE, "Dave", AT + 30), AT + 30).await?;
    e.handle(&say(DAVE, "Dave", AT + 31), AT + 31).await?;
    sqlx::query(&e.db.sql(
        "UPDATE message_history SET accepted=0 WHERE tenant=? AND chat_id=? AND user_id=? AND sent_at=?",
    ))
    .bind(&e.tenant)
    .bind(CHAT)
    .bind(DAVE)
    .bind(AT + 31)
    .execute(&e.db.pool)
    .await?;
    // A bot's messages count for nobody.
    for i in 0..4 {
        e.handle(
            &post(
                json!({"id":571,"is_bot":true,"first_name":"SomeBot"}),
                "beep",
                AT + 40 + i,
            ),
            AT + 40 + i,
        )
        .await?;
    }
    // Nobody can enter: talking is taking part.
    assert!(
        lottery::join(&e.db, &scope, &item, ERIN, &json!({}), AT + 50)
            .await
            .is_err()
    );
    // /lottery during the contest: the standing so far, most first.
    let effects = e
        .handle(&post(user(OWNER, "O"), "/lottery", AT + 60), AT + 60)
        .await?;
    let text = effects
        .iter()
        .find(|x| x.method == "sendMessage")
        .expect("an answer")
        .body["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        text.contains("🎁 <b>每周发言活跃奖励</b>（发言排名）")
            && text.contains("截止：")
            && text.contains("目前排名（发言条数）：")
            && text.contains("1. Bob — 3 条\n2. Alice — 3 条\n3. Carol — 1 条"),
        "{text}"
    );
    assert!(!text.contains("目前参加"), "{text}");
    // After the deadline: Erin is too late.
    for i in 0..9 {
        e.handle(&say(ERIN, "Erin", AT + 1100 + i), AT + 1100 + i)
            .await?;
    }
    // The scheduled draw runs late; the contest still ends at its deadline.
    pump(&e, AT + 2000).await?;
    assert_eq!(lottery::get(&e.db, &e.tenant, &item.id).await?.2, "drawn");
    // Most first; on three each, Bob got there first; Carol's one came
    // before Dave's; Dave is fourth.
    assert_eq!(
        lottery::draw(&e.db, &scope, &item.id, AT + 2001).await?,
        vec![BOB, ALICE, CAROL]
    );
    let results = api.results("开奖结果");
    assert!(
        results.contains(
            "每周发言活跃奖励\n开奖结果（按发言条数）\n\
             1. <a href=\"tg://user?id=43\">43</a> — 发言 3 条\n\
             2. <a href=\"tg://user?id=42\">42</a> — 发言 3 条\n\
             3. <a href=\"tg://user?id=44\">44</a> — 发言 1 条"
        ),
        "{results}"
    );
    assert!(!results.contains("id=45") && !results.contains("id=46"));
    // Winners are told privately, as in the other lotteries.
    for winner in [BOB, ALICE, CAROL] {
        assert_eq!(api.sent(winner).len(), 1, "{winner}");
    }
    assert!(api.sent(DAVE).is_empty() && api.sent(ERIN).is_empty());
    // The group's announcement explained the contest, with no entry button.
    let announced = &api.sent(CHAT)[0];
    let announced_text = announced["text"].as_str().unwrap();
    assert!(
        announced_text.contains("截止时间：")
            && announced_text.contains("前 3 名中奖")
            && announced_text.contains("不用报名"),
        "{announced_text}"
    );
    assert!(announced.get("reply_markup").is_none(), "{announced}");
    Ok(())
}

#[tokio::test]
async fn a_talk_contest_draft_lists_a_deadline_and_no_entry_conditions() -> Result<()> {
    let (e, _) = setup().await?;
    let menu = e.handle(&click(&format!("new:lot:{CHAT}")), AT).await?;
    let (text, _) = page(&menu);
    assert!(
        text.contains("发言排名：不用报名，从发布到截止统计每位成员在本群的发言条数"),
        "{text}"
    );
    let talk = button(&menu, "发言排名").expect("the talk type");
    assert_eq!(talk, format!("new:lot:{CHAT}:talk"));
    let (text, buttons) = page(&e.handle(&click(&talk), AT).await?);
    assert!(text.contains("发言排名抽奖"), "{text}");
    for shown in [
        "名称",
        "抽奖类型：发言排名",
        "奖品",
        "中奖人数",
        "截止时间（开奖）",
    ] {
        assert!(buttons.contains(shown), "{shown}: {buttons}");
    }
    for hidden in [
        "参加所需积分",
        "骰子目标点数",
        "报到关键词",
        "最低合格发言数",
        "必须设置头像",
        "达到人数自动开奖",
        "开奖时间：",
    ] {
        assert!(!buttons.contains(hidden), "{hidden}: {buttons}");
    }
    Ok(())
}
