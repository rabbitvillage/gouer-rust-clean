//! 發言檢查's 必須訂閱頻道 with the penalty 「警告」 (10-03, the owner's list
//! for the Dutch host): the group's warning says it is for not subscribing
//! and carries a button to each channel missed. Warnings for the other
//! conditions, and every other penalty, are as they were.
//!
//! A required channel the platform will not answer for (10-03, later the
//! same day): a wrong number, or the bot no longer its administrator,
//! failed every member's message. Such a channel is passed over now, and
//! asked about when the list is entered, so that it is refused there.
use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        editor::error_text,
        engine::Engine,
        settings,
    },
    db::Database,
    model::{Effect, Update},
    moderation::rules::{Penalty, SpeakSettings},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const NEWS: i64 = -100555;
const DEALS: i64 = -100556;
const AT: i64 = 1_800_000_000;
const OWNER: i64 = 1;
const MEMBER: i64 = 42;
const BOT: i64 = 99;

#[derive(Default)]
struct Api {
    calls: Mutex<Vec<(String, Value)>>,
    /// (channel, member) pairs: who has subscribed to what.
    subscribed: Mutex<HashSet<(i64, i64)>>,
    /// What getChat tells of a channel; one not listed is refused.
    channels: Mutex<HashMap<i64, Value>>,
    /// Channels this bot is an administrator of.
    administered: Mutex<HashSet<i64>>,
    /// What asking who is in a channel fails with, instead of an answer.
    membership_fails: Mutex<HashMap<i64, ApiError>>,
    /// What describing a channel fails with, instead of an answer.
    description_fails: Mutex<HashMap<i64, ApiError>>,
}
impl Api {
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, b)| b.clone())
            .collect()
    }
    fn channel(&self, id: i64, info: Value) {
        self.channels.lock().unwrap().insert(id, info);
    }
    /// How often the platform was asked about this chat, by any method.
    fn asked_about(&self, chat: i64) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, b)| b["chat_id"] == chat)
            .count()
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
            "getChatMember" if chat != CHAT => {
                if let Some(failure) = self.membership_fails.lock().unwrap().get(&chat) {
                    return Err(failure.clone());
                }
                let user = body["user_id"].as_i64().unwrap();
                if user == BOT && self.administered.lock().unwrap().contains(&chat) {
                    json!({"status":"administrator","can_invite_users":true,"user":{"id":BOT}})
                } else if self.subscribed.lock().unwrap().contains(&(chat, user)) {
                    json!({"status":"member","user":{"id":user}})
                } else {
                    json!({"status":"left","user":{"id":user}})
                }
            }
            "getChatMember" if body["user_id"] == OWNER => {
                json!({"status":"creator","user":{"id":OWNER}})
            }
            "getChatMember" if body["user_id"] == BOT => {
                json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"user":{"id":BOT}})
            }
            "getChatMember" => json!({"status":"member","user":{"id":body["user_id"]}}),
            "getChat" if chat != CHAT => {
                if let Some(failure) = self.description_fails.lock().unwrap().get(&chat) {
                    return Err(failure.clone());
                }
                match self.channels.lock().unwrap().get(&chat) {
                    Some(info) => info.clone(),
                    None => {
                        return Err(ApiError::Rejected {
                            code: 400,
                            retry_after: None,
                        });
                    }
                }
            }
            "getChat" => json!({"id":CHAT,"type":"supergroup","title":"兔測"}),
            "getChatMemberCount" => json!(321),
            "getUserProfilePhotos" => json!({"total_count":1,"photos":[]}),
            "sendMessage" => json!({"message_id":500,"date":AT,"chat":{"id":chat}}),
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
    api.channel(
        NEWS,
        json!({"id":NEWS,"type":"channel","title":"官方<頻道>","username":"official_news"}),
    );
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
    Ok((e, api))
}
async fn rule(e: &Engine, settings: SpeakSettings) -> Result<()> {
    e.db.put_settings(&e.scope(CHAT), "speak", &settings).await
}
/// 發言檢查 on, warning first, with these channels required.
fn warning(channels: &[i64]) -> SpeakSettings {
    SpeakSettings {
        enabled: true,
        required_channels: channels.to_vec(),
        penalty: Penalty::Warn,
        ..Default::default()
    }
}
/// The member says something in the group; `from` adds to who they are.
fn says(id: i64, from: Value) -> Update {
    let mut user = json!({"id":MEMBER,"first_name":"Member","username":"member42"});
    for (key, value) in from.as_object().unwrap() {
        user[key] = value.clone();
    }
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"兔測"},"from":user,"text":"hello"}}))
    .unwrap()
}
/// The group's warning among the effects.
fn notice(effects: &[Effect]) -> &Effect {
    effects
        .iter()
        .find(|e| e.method == "sendMessage" && e.body["chat_id"] == CHAT)
        .expect("a notice to the group")
}
fn buttons(effect: &Effect) -> Vec<(String, String)> {
    effect.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| row.as_array().into_iter().flatten())
        .map(|b| {
            (
                b["text"].as_str().unwrap_or_default().to_owned(),
                b["url"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}
const WHO: &str = "<a href=\"tg://user?id=42\">Member</a>";

#[tokio::test]
async fn an_unsubscribed_member_is_told_why_and_given_the_channel() -> Result<()> {
    let (e, _) = setup().await?;
    rule(&e, warning(&[NEWS])).await?;
    let effects = e.handle(&says(1, json!({})), AT).await?;
    // The message goes and the group is told, as for every warning.
    assert_eq!(
        effects
            .iter()
            .map(|x| x.method.as_str())
            .collect::<Vec<_>>(),
        ["deleteMessage", "sendMessage"]
    );
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!(
            "⚠️ 用戶 {WHO} 已被警告 (1/3)。\n原因：未訂閱頻道「官方&lt;頻道&gt;」。請點下方按鈕訂閱後再發言。"
        )
    );
    assert_eq!(said.body["parse_mode"], "HTML");
    assert_eq!(
        buttons(said),
        [(
            "📢 訂閱頻道".to_owned(),
            "https://t.me/official_news".to_owned()
        )]
    );
    // It still deletes itself as the group set (30 seconds unless changed).
    assert_eq!(said.body["_after_send"]["delete_after"], 30);
    Ok(())
}

#[tokio::test]
async fn a_subscribed_member_speaks_and_other_conditions_read_as_before() -> Result<()> {
    let (e, api) = setup().await?;
    rule(&e, warning(&[NEWS])).await?;
    api.subscribed.lock().unwrap().insert((NEWS, MEMBER));
    let effects = e.handle(&says(1, json!({})), AT).await?;
    assert!(
        effects
            .iter()
            .all(|x| x.method != "deleteMessage" && x.method != "sendMessage"),
        "{effects:?}"
    );

    // Warned for something else alone: the notice every rule posts, without
    // a reason line or a button.
    rule(
        &e,
        SpeakSettings {
            require_last_name: true,
            ..warning(&[NEWS])
        },
    )
    .await?;
    let effects = e.handle(&says(2, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(said.body["text"], format!("⚠️ 用戶 {WHO} 已被警告 (1/3)。"));
    assert!(said.body.get("reply_markup").is_none());
    // The channel was not asked about: nobody missed it.
    assert!(api.calls("getChat").iter().all(|b| b["chat_id"] != NEWS));
    Ok(())
}

#[tokio::test]
async fn everything_lacking_is_named_and_each_missed_channel_linked() -> Result<()> {
    let (e, api) = setup().await?;
    // A private channel is reached by the bot's invite link there.
    api.channel(
        DEALS,
        json!({"id":DEALS,"type":"channel","title":"優惠快訊","invite_link":"https://t.me/+AbCdEf"}),
    );
    rule(
        &e,
        SpeakSettings {
            require_last_name: true,
            require_premium: true,
            ..warning(&[NEWS, DEALS])
        },
    )
    .await?;
    let effects = e.handle(&says(1, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!(
            "⚠️ 用戶 {WHO} 已被警告 (1/3)。\n原因：未訂閱頻道「官方&lt;頻道&gt;」、未訂閱頻道「優惠快訊」、未設定姓氏、不是 Telegram Premium 會員。請點下方按鈕訂閱後再發言。"
        )
    );
    // Several channels are told apart by name, one row each.
    assert_eq!(
        buttons(said),
        [
            (
                "📢 訂閱「官方<頻道>」".to_owned(),
                "https://t.me/official_news".to_owned()
            ),
            (
                "📢 訂閱「優惠快訊」".to_owned(),
                "https://t.me/+AbCdEf".to_owned()
            ),
        ]
    );
    assert_eq!(
        said.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Subscribed to one: only the other is named and linked.
    api.subscribed.lock().unwrap().insert((NEWS, MEMBER));
    let effects = e
        .handle(&says(2, json!({"last_name":"Ber","is_premium":true})), AT)
        .await?;
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!(
            "⚠️ 用戶 {WHO} 已被警告 (2/3)。\n原因：未訂閱頻道「優惠快訊」。請點下方按鈕訂閱後再發言。"
        )
    );
    assert_eq!(
        buttons(said),
        [("📢 訂閱頻道".to_owned(), "https://t.me/+AbCdEf".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn a_channel_without_a_link_or_a_name_is_still_given_as_the_reason() -> Result<()> {
    let (e, api) = setup().await?;
    // A private channel where the bot holds no invite link: named, no button.
    api.channel(NEWS, json!({"id":NEWS,"type":"channel","title":"內部頻道"}));
    rule(&e, warning(&[NEWS])).await?;
    let effects = e.handle(&says(1, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!("⚠️ 用戶 {WHO} 已被警告 (1/3)。\n原因：未訂閱頻道「內部頻道」。請先訂閱後再發言。")
    );
    assert!(said.body.get("reply_markup").is_none());

    // A channel the platform will not describe (DEALS is not listed): the
    // warning is still posted, and still says why.
    rule(&e, warning(&[DEALS])).await?;
    let effects = e.handle(&says(2, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!("⚠️ 用戶 {WHO} 已被警告 (2/3)。\n原因：未訂閱指定頻道。請先訂閱後再發言。")
    );
    assert!(said.body.get("reply_markup").is_none());
    Ok(())
}

#[tokio::test]
async fn the_reason_stays_at_the_limit_and_the_channel_is_asked_once() -> Result<()> {
    let (e, api) = setup().await?;
    rule(
        &e,
        SpeakSettings {
            warn_limit: 2,
            ..warning(&[NEWS])
        },
    )
    .await?;
    e.handle(&says(1, json!({})), AT).await?;
    let effects = e.handle(&says(2, json!({})), AT).await?;
    assert_eq!(
        effects
            .iter()
            .map(|x| x.method.as_str())
            .collect::<Vec<_>>(),
        ["deleteMessage", "restrictChatMember", "sendMessage"]
    );
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!(
            "⚠️ 用戶 {WHO} 已被警告 (2/2)，達到上限，已禁言 60 分鐘。\n原因：未訂閱頻道「官方&lt;頻道&gt;」。請點下方按鈕訂閱後再發言。"
        )
    );
    assert_eq!(buttons(said)[0].1, "https://t.me/official_news");
    // The channel's name and link are reused for a few minutes.
    let asked = api
        .calls("getChat")
        .iter()
        .filter(|b| b["chat_id"] == NEWS)
        .count();
    assert_eq!(asked, 1);
    Ok(())
}

#[tokio::test]
async fn the_reason_reads_in_simplified_and_english_too() -> Result<()> {
    use gouer::moderation::rules::Missing;
    // The group's notices are in the deployment's language (zh-TW in this
    // test process, as above); the other two, as they are written.
    let channels = [(
        Some("News".to_owned()),
        Some("https://t.me/news".to_owned()),
    )];
    let reason = gouer::moderation::warnings::unsubscribed(
        "zh-CN",
        &[Missing::Channel(NEWS), Missing::Username],
        &channels,
    )
    .unwrap();
    assert_eq!(
        reason.text,
        "原因：未订阅频道「News」、未设置用户名。请点下方按钮订阅后再发言。"
    );
    assert_eq!(reason.buttons[0][0]["text"], "📢 订阅频道");
    let reason = gouer::moderation::warnings::unsubscribed(
        "en",
        &[Missing::Channel(NEWS), Missing::Photo],
        &channels,
    )
    .unwrap();
    assert_eq!(
        reason.text,
        "Reason: not subscribed to “News”, no profile photo set. Tap the button below to subscribe, then post again."
    );
    assert_eq!(reason.buttons[0][0]["text"], "📢 Subscribe");
    // No channel missed: no reason line at all.
    assert!(
        gouer::moderation::warnings::unsubscribed("zh-CN", &[Missing::Username], &[]).is_none()
    );
    Ok(())
}

#[tokio::test]
async fn other_penalties_post_no_notice_and_do_not_ask_about_the_channel() -> Result<()> {
    for penalty in [Penalty::Delete, Penalty::Mute, Penalty::Kick, Penalty::Ban] {
        let (e, api) = setup().await?;
        rule(
            &e,
            SpeakSettings {
                penalty: penalty.clone(),
                ..warning(&[NEWS])
            },
        )
        .await?;
        let effects = e.handle(&says(1, json!({})), AT).await?;
        assert_eq!(effects[0].method, "deleteMessage", "{penalty:?}");
        assert!(
            effects.iter().all(|x| x.method != "sendMessage"),
            "{penalty:?}: {effects:?}"
        );
        assert!(
            api.calls("getChat").iter().all(|b| b["chat_id"] != NEWS),
            "{penalty:?}"
        );
    }
    Ok(())
}

// 必須訂閱頻道 the platform will not answer for, and what is asked when the
// list is entered (10-03).

fn rejected(code: i64) -> ApiError {
    ApiError::Rejected {
        code,
        retry_after: None,
    }
}
/// The member sends this text in the group.
fn asks(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"兔測"},
        "from":{"id":MEMBER,"first_name":"Member","username":"member42"},"text":text}}))
    .unwrap()
}
/// The owner presses a button of the private panel.
fn presses(id: i64, data: &str) -> Update {
    serde_json::from_value(
        json!({"update_id":id,"callback_query":{"id":format!("cb{id}"),
        "from":{"id":OWNER,"first_name":"Owner"},"data":data,
        "message":{"message_id":900,"date":AT,"chat":{"id":OWNER,"type":"private"},
            "from":{"id":BOT,"is_bot":true,"first_name":"Bot"},"text":"menu"}}}),
    )
    .unwrap()
}
/// The owner types this in the private chat.
fn types(id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":OWNER,"type":"private"},
        "from":{"id":OWNER,"first_name":"Owner"},"text":text}}))
    .unwrap()
}
fn untouched(effects: &[Effect]) -> bool {
    effects
        .iter()
        .all(|x| x.method != "deleteMessage" && x.method != "sendMessage")
}
/// The owner opens 必須訂閱頻道's input.
async fn opened(e: &Engine) -> Result<Vec<Effect>> {
    e.handle(
        &presses(800, &format!("f:{CHAT}:speak:required_channels")),
        AT,
    )
    .await
}
async fn stored(e: &Engine) -> Result<(Value, i64)> {
    e.db.settings_snapshot(&e.scope(CHAT), "speak").await
}
/// The entry is refused with something to tell the owner in every
/// language, nothing is kept, and the input stays open to be corrected.
async fn refused(e: &Engine, id: i64, text: &str) -> Result<[String; 3]> {
    let before = stored(e).await?;
    let error = e.handle(&types(id, text), AT).await.unwrap_err();
    let told = ["zh-TW", "zh-CN", "en"].map(|language| {
        error_text(&error, language).unwrap_or_else(|| panic!("nothing to tell: {error}"))
    });
    assert_eq!(stored(e).await?, before, "{text}");
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_some(),
        "{text}"
    );
    Ok(told)
}

#[test]
fn only_what_asking_again_cannot_change_counts_as_refused() {
    for refusal in [
        rejected(400),
        rejected(403),
        rejected(404),
        ApiError::ScopeDenied,
    ] {
        assert!(refusal.refused(), "{refusal:?}");
    }
    for passing in [
        ApiError::Rejected {
            code: 429,
            retry_after: Some(3),
        },
        rejected(500),
        rejected(502),
        ApiError::Transport,
        ApiError::InvalidResponse,
    ] {
        assert!(!passing.refused(), "{passing:?}");
    }
}

#[tokio::test]
async fn a_channel_the_platform_will_not_answer_for_is_passed_over() -> Result<()> {
    // A wrong number (400), a channel the bot was removed from (403), one
    // outside the deployment's scope: asking again changes nothing, so the
    // member is not held to it and the message goes on to what follows.
    for refusal in [rejected(400), rejected(403), ApiError::ScopeDenied] {
        let (e, api) = setup().await?;
        rule(&e, warning(&[NEWS])).await?;
        api.membership_fails
            .lock()
            .unwrap()
            .insert(NEWS, refusal.clone());
        let effects = e.handle(&says(1, json!({})), AT).await?;
        assert!(untouched(&effects), "{refusal:?}: {effects:?}");
        // What comes after 發言檢查 runs: the member's /id is answered.
        let effects = e.handle(&asks(2, "/id"), AT).await?;
        let answer = effects
            .iter()
            .find(|x| x.method == "sendMessage")
            .unwrap_or_else(|| panic!("{refusal:?}: no answer in {effects:?}"));
        assert_eq!(
            answer.body["text"],
            format!("使用者編號：{MEMBER}\n聊天編號：{CHAT}"),
            "{refusal:?}"
        );
        // The channel is asked about once a message.
        assert_eq!(api.asked_about(NEWS), 2, "{refusal:?}");
    }
    Ok(())
}

#[tokio::test]
async fn what_can_be_checked_is_still_required_beside_a_channel_that_cannot() -> Result<()> {
    let (e, api) = setup().await?;
    api.channel(
        DEALS,
        json!({"id":DEALS,"type":"channel","title":"優惠快訊","username":"deals"}),
    );
    api.membership_fails
        .lock()
        .unwrap()
        .insert(NEWS, rejected(400));
    rule(&e, warning(&[NEWS, DEALS])).await?;
    // The channel that answers is missed: named and linked, alone.
    let effects = e.handle(&says(1, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(
        said.body["text"],
        format!(
            "⚠️ 用戶 {WHO} 已被警告 (1/3)。\n原因：未訂閱頻道「優惠快訊」。請點下方按鈕訂閱後再發言。"
        )
    );
    assert_eq!(
        buttons(said),
        [("📢 訂閱頻道".to_owned(), "https://t.me/deals".to_owned())]
    );
    // Subscribed to it: nothing is held against the member.
    api.subscribed.lock().unwrap().insert((DEALS, MEMBER));
    assert!(untouched(&e.handle(&says(2, json!({})), AT).await?));

    // Another condition is still asked for; no channel was missed, so the
    // warning has no reason line.
    rule(
        &e,
        SpeakSettings {
            require_last_name: true,
            ..warning(&[NEWS])
        },
    )
    .await?;
    let effects = e.handle(&says(3, json!({})), AT).await?;
    let said = notice(&effects);
    assert_eq!(said.body["text"], format!("⚠️ 用戶 {WHO} 已被警告 (2/3)。"));
    assert!(said.body.get("reply_markup").is_none());
    Ok(())
}

#[tokio::test]
async fn a_rate_limit_or_a_lost_connection_still_fails_the_message_to_be_tried_again() -> Result<()>
{
    for failure in [
        ApiError::Rejected {
            code: 429,
            retry_after: Some(3),
        },
        rejected(502),
        ApiError::Transport,
        ApiError::InvalidResponse,
    ] {
        let (e, api) = setup().await?;
        rule(&e, warning(&[NEWS])).await?;
        api.membership_fails
            .lock()
            .unwrap()
            .insert(NEWS, failure.clone());
        let error = e.handle(&says(1, json!({})), AT).await.unwrap_err();
        // Nothing to tell anyone: the update is kept and tried again.
        for language in ["zh-TW", "zh-CN", "en"] {
            assert!(error_text(&error, language).is_none(), "{failure:?}");
        }
        // Answered the next time, the member is held to the channel as ever.
        api.membership_fails.lock().unwrap().clear();
        let effects = e.handle(&says(1, json!({})), AT).await?;
        assert_eq!(effects[0].method, "deleteMessage", "{failure:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_channel_is_asked_about_before_it_is_kept() -> Result<()> {
    let (e, api) = setup().await?;
    opened(&e).await?;

    // A member's number, as the example used to show: no channel has one,
    // and the platform is not asked.
    let told = refused(&e, 1, "123456789").await?;
    assert_eq!(
        told,
        [
            "123456789：頻道編號是 -100 開頭的負數，例如 -1001234567890。",
            "123456789：频道编号是 -100 开头的负数，例如 -1001234567890。",
            "123456789: A channel's ID is a negative number starting with -100, e.g. -1001234567890.",
        ]
    );
    assert_eq!(api.asked_about(123456789), 0);

    // A number the platform does not know.
    let told = refused(&e, 2, "-100777").await?;
    assert_eq!(
        told,
        [
            "-100777：找不到這個頻道。請確認編號（-100 開頭），並先把機器人加為該頻道的管理員。",
            "-100777：找不到这个频道。请确认编号（-100 开头），并先把机器人加为该频道的管理员。",
            "-100777: This channel could not be found. Check its ID (it starts with -100) and make the bot an administrator of the channel first.",
        ]
    );

    // A channel the bot is not an administrator of: it could not tell who
    // has subscribed.
    let told = refused(&e, 3, &NEWS.to_string()).await?;
    assert_eq!(
        told,
        [
            "-100555：機器人不是這個頻道的管理員。請先把機器人加為該頻道的管理員，再重新輸入。",
            "-100555：机器人不是这个频道的管理员。请先把机器人加为该频道的管理员，再重新输入。",
            "-100555: The bot is not an administrator of this channel. Make it one there, then enter the ID again.",
        ]
    );
    // Removed from it, the platform refuses the question itself: the same.
    api.membership_fails
        .lock()
        .unwrap()
        .insert(NEWS, rejected(403));
    assert_eq!(refused(&e, 4, &NEWS.to_string()).await?, told);
    api.membership_fails.lock().unwrap().clear();

    // An administrator there: kept, and the input closes.
    api.administered.lock().unwrap().insert(NEWS);
    e.handle(&types(5, &format!(" {NEWS} \n")), AT).await?;
    assert_eq!(stored(&e).await?.0["required_channels"], json!([NEWS]));
    assert!(
        settings::session(&e.db, &e.tenant, OWNER, AT)
            .await?
            .is_none()
    );

    // Of two, the one at fault is named and neither is kept.
    api.channel(
        DEALS,
        json!({"id":DEALS,"type":"channel","title":"優惠快訊"}),
    );
    opened(&e).await?;
    let told = refused(&e, 6, &format!("{NEWS}\n{DEALS}")).await?;
    assert!(
        told[0].starts_with("-100556：機器人不是這個頻道的管理員。"),
        "{told:?}"
    );
    assert_eq!(stored(&e).await?.0["required_channels"], json!([NEWS]));
    api.administered.lock().unwrap().insert(DEALS);
    e.handle(&types(7, &format!("{NEWS}\n{DEALS}")), AT).await?;
    assert_eq!(
        stored(&e).await?.0["required_channels"],
        json!([NEWS, DEALS])
    );

    // 「-」 clears the list without asking about anything.
    opened(&e).await?;
    let asked = (api.asked_about(NEWS), api.asked_about(DEALS));
    e.handle(&types(8, "-"), AT).await?;
    assert_eq!(stored(&e).await?.0["required_channels"], json!([]));
    assert_eq!((api.asked_about(NEWS), api.asked_about(DEALS)), asked);
    Ok(())
}

#[tokio::test]
async fn a_lookup_that_fails_for_now_keeps_nothing_and_is_tried_again() -> Result<()> {
    for failure in [
        ApiError::Rejected {
            code: 429,
            retry_after: Some(3),
        },
        ApiError::Transport,
    ] {
        // Describing the channel, then asking about the bot in it.
        for describing in [true, false] {
            let (e, api) = setup().await?;
            api.administered.lock().unwrap().insert(NEWS);
            opened(&e).await?;
            let fails = if describing {
                &api.description_fails
            } else {
                &api.membership_fails
            };
            fails.lock().unwrap().insert(NEWS, failure.clone());
            let before = stored(&e).await?;
            let error = e
                .handle(&types(1, &NEWS.to_string()), AT)
                .await
                .unwrap_err();
            // Not the owner's mistake: nothing is said, the update is retried.
            for language in ["zh-TW", "zh-CN", "en"] {
                assert!(
                    error_text(&error, language).is_none(),
                    "{failure:?} {describing}"
                );
            }
            assert_eq!(stored(&e).await?, before);
            // The same entry, once the platform answers.
            fails.lock().unwrap().clear();
            e.handle(&types(1, &NEWS.to_string()), AT).await?;
            assert_eq!(stored(&e).await?.0["required_channels"], json!([NEWS]));
        }
    }
    Ok(())
}

#[tokio::test]
async fn more_than_twenty_channels_are_refused_before_any_is_asked_about() -> Result<()> {
    let (e, api) = setup().await?;
    opened(&e).await?;
    let channels: Vec<i64> = (0..21).map(|n| -100_900 - n).collect();
    for channel in &channels {
        api.channel(*channel, json!({"id":channel,"type":"channel","title":"C"}));
        api.administered.lock().unwrap().insert(*channel);
    }
    let lines = |ids: &[i64]| {
        ids.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let told = refused(&e, 1, &lines(&channels)).await?;
    assert_eq!(
        told,
        [
            "最多 20 個群組或頻道。",
            "最多 20 个群组或频道。",
            "Up to 20 groups or channels.",
        ]
    );
    assert!(channels.iter().all(|c| api.asked_about(*c) == 0));
    // Twenty are kept.
    e.handle(&types(2, &lines(&channels[..20])), AT).await?;
    assert_eq!(
        stored(&e).await?.0["required_channels"],
        json!(&channels[..20])
    );
    Ok(())
}

#[tokio::test]
async fn the_input_shows_a_channels_number_and_what_the_bot_needs() -> Result<()> {
    let (e, _) = setup().await?;
    let shown = |effects: Vec<Effect>| {
        effects
            .iter()
            .filter_map(|x| x.body["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    for (language, example, needs) in [
        (
            "zh-TW",
            "例如:\n-1001234567890\n-1009876543210",
            "頻道編號是 -100 開頭的負數。機器人要先是該頻道的管理員，才查得到成員有沒有訂閱；查不到的頻道不會存檔。",
        ),
        (
            "zh-CN",
            "例如:\n-1001234567890\n-1009876543210",
            "频道编号是 -100 开头的负数。机器人要先是该频道的管理员，才查得到成员有没有订阅；查不到的频道不会保存。",
        ),
        (
            "en",
            "e.g.:\n-1001234567890\n-1009876543210",
            "A channel's ID is a negative number starting with -100. The bot must be an administrator of the channel to tell who has subscribed; a channel it cannot check is not saved.",
        ),
    ] {
        e.handle(&types(1, &format!("/language {language}")), AT)
            .await?;
        let prompt = shown(opened(&e).await?);
        assert!(prompt.contains(example), "{language}: {prompt}");
        assert!(prompt.contains(needs), "{language}: {prompt}");
        // No member's number in it any more.
        assert!(!prompt.contains("123456789\n"), "{language}: {prompt}");
    }
    // 清理's whitelist holds members, and still shows their kind of number.
    let prompt = shown(
        e.handle(&presses(801, &format!("f:{CHAT}:cleanup:whitelist")), AT)
            .await?,
    );
    assert!(prompt.contains("123456789\n987654321"), "{prompt}");
    Ok(())
}
