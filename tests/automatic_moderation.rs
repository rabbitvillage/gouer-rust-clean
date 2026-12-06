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
    moderation::rules::{Penalty, SpamSettings, SpeakSettings, WordsSettings},
    runtime::execute_job_at,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<(String, Value)>>,
    ban_response: Mutex<Option<Value>>,
    unavailable: Mutex<bool>,
    /// Private chats refuse the bot (never opened, or blocked): 403.
    private_refused: Mutex<bool>,
}
impl Api {
    fn member(&self, id: i64, value: Value) {
        self.members.lock().unwrap().insert(id, value);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, v)| v.clone())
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
        if *self.unavailable.lock().unwrap() && method == "getChatMember" {
            return Err(ApiError::Transport);
        }
        if *self.private_refused.lock().unwrap()
            && method == "sendMessage"
            && body["chat_id"].as_i64().is_some_and(|chat| chat > 0)
        {
            return Err(ApiError::Rejected {
                code: 403,
                retry_after: None,
            });
        }
        Ok(match method {
            "getChatMember" => self.members.lock().unwrap().get(&body["user_id"].as_i64().unwrap()).cloned().unwrap_or_else(|| {
                if body["user_id"] == 99 { json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true}) }
                else { json!({"status":"member"}) }
            }),
            "getChat" => json!({"id":CHAT,"type":"supergroup"}),
            "banChatMember" => self.ban_response.lock().unwrap().clone().unwrap_or(json!(true)),
            "getUserProfilePhotos" => json!({"total_count":0,"photos":[]}),
            "sendMessage" => json!({"message_id":9000,"chat":{"id":body["chat_id"]}}),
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
    Ok((
        Engine {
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
        },
        api,
    ))
}
fn update(edited: bool) -> Update {
    let mut value = json!({"update_id":10});
    value[if edited { "edited_message" } else { "message" }] = json!({"message_id":1,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup"},"from":{"id":42,"first_name":"Member"},"text":"spam https://example.test"});
    serde_json::from_value(value).unwrap()
}
async fn policy(e: &Engine, module: &str, penalty: Penalty) -> Result<()> {
    match module {
        "words" => {
            e.db.put_settings(
                &e.scope(CHAT),
                module,
                &WordsSettings {
                    enabled: true,
                    words: vec!["spam".into()],
                    penalty,
                    // The guarded actions are what these read; the private
                    // notice has its own tests below.
                    notify_private: false,
                    ..Default::default()
                },
            )
            .await
        }
        "spam" => {
            e.db.put_settings(
                &e.scope(CHAT),
                module,
                &SpamSettings {
                    enabled: true,
                    links: true,
                    penalty,
                    ..Default::default()
                },
            )
            .await
        }
        "speak" => {
            e.db.put_settings(
                &e.scope(CHAT),
                module,
                &SpeakSettings {
                    enabled: true,
                    require_username: true,
                    penalty,
                    ..Default::default()
                },
            )
            .await
        }
        _ => unreachable!(),
    }
}
async fn enqueue(e: &Engine, effects: &[Effect]) -> Result<()> {
    let mut tx = e.db.pool.begin().await?;
    e.db.enqueue_effects_tx(
        &mut tx,
        &uuid::Uuid::new_v4().to_string(),
        &e.tenant,
        effects,
        AT,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
async fn next(e: &Engine, at: i64) -> Result<String> {
    let job = e.db.claim_job(&e.tenant, at).await?.unwrap();
    execute_job_at(e, &job, at).await?;
    Ok(
        sqlx::query_scalar(&e.db.sql("SELECT state FROM jobs WHERE id=?"))
            .bind(job.id)
            .fetch_one(&e.db.pool)
            .await?,
    )
}
async fn drain(e: &Engine, at: i64) -> Result<()> {
    for _ in 0..10 {
        let Some(job) = e.db.claim_job(&e.tenant, at).await? else {
            return Ok(());
        };
        execute_job_at(e, &job, at).await?;
    }
    anyhow::bail!("queue did not drain")
}

#[tokio::test]
async fn all_three_policies_execute_guarded_actions_and_strip_private_metadata() -> Result<()> {
    for module in ["words", "spam", "speak"] {
        for edited in [false, true] {
            let (e, api) = setup().await?;
            policy(&e, module, Penalty::Mute).await?;
            enqueue(&e, &e.handle(&update(edited), AT).await?).await?;
            drain(&e, AT + 1).await?;
            assert_eq!(api.calls("deleteMessage").len(), 1);
            let calls = api.calls("restrictChatMember");
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["until_date"], AT + 3600);
            assert!(calls[0].get("_automatic_moderation").is_none());
            assert!(calls[0].get("_moderation_log").is_none());
            // The mute went on the moderation log as the rule's (09-28); the
            // removal alone did not.
            let logged: Vec<(i64, i64, String, String)> = sqlx::query_as(&e.db.sql(
                "SELECT actor,target,action,detail FROM moderation_log WHERE tenant=? AND chat_id=?",
            ))
            .bind(&e.tenant)
            .bind(CHAT)
            .fetch_all(&e.db.pool)
            .await?;
            assert_eq!(logged.len(), 1, "{module}");
            let (actor, target, action, detail) = &logged[0];
            let detail: Value = serde_json::from_str(detail)?;
            assert_eq!((*actor, *target, action.as_str()), (0, 42, "mute"));
            assert_eq!(detail, json!({"seconds":3600,"source":module}));
        }
    }
    Ok(())
}

#[tokio::test]
async fn stale_policy_target_rights_and_unavailable_checks_cancel_before_deleting() -> Result<()> {
    for module in ["words", "spam", "speak"] {
        for case in 0..6 {
            let (e, api) = setup().await?;
            policy(&e, module, Penalty::Ban).await?;
            enqueue(&e, &e.handle(&update(false), AT).await?).await?;
            match case {
                0 => {
                    e.db.edit_settings(&e.scope(CHAT), module, |mut v| {
                        v["enabled"] = json!(false);
                        Ok(v)
                    })
                    .await?
                }
                1 => policy(&e, module, Penalty::Ban).await?, // Same values, new revision.
                2 => api.member(42, json!({"status":"administrator"})),
                3 => api.member(
                    99,
                    json!({"status":"administrator","can_delete_messages":true}),
                ),
                4 => {}
                _ => *api.unavailable.lock().unwrap() = true,
            }
            assert_eq!(
                next(&e, if case == 4 { AT + 301 } else { AT + 1 }).await?,
                "cancelled"
            );
            assert!(api.calls("deleteMessage").is_empty());
            assert!(api.calls("banChatMember").is_empty());
        }
    }
    Ok(())
}

#[tokio::test]
async fn target_promotion_after_deletion_blocks_following_ban() -> Result<()> {
    let (e, api) = setup().await?;
    policy(&e, "words", Penalty::Ban).await?;
    enqueue(&e, &e.handle(&update(false), AT).await?).await?;
    assert_eq!(next(&e, AT).await?, "done");
    api.member(42, json!({"status":"creator"}));
    assert_eq!(next(&e, AT + 1).await?, "cancelled");
    assert!(api.calls("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn confirmed_kick_cleanup_survives_policy_disable_but_false_receipt_does_not() -> Result<()> {
    for confirmed in [true, false] {
        let (e, api) = setup().await?;
        policy(&e, "spam", Penalty::Kick).await?;
        enqueue(&e, &e.handle(&update(false), AT).await?).await?;
        assert_eq!(next(&e, AT).await?, "done");
        *api.ban_response.lock().unwrap() = Some(json!(confirmed));
        assert_eq!(
            next(&e, AT + 1).await?,
            if confirmed { "done" } else { "uncertain" }
        );
        assert_eq!(api.calls("banChatMember")[0]["until_date"], AT + 61);
        e.db.edit_settings(&e.scope(CHAT), "spam", |mut v| {
            v["enabled"] = json!(false);
            Ok(v)
        })
        .await?;
        drain(&e, AT + 2).await?;
        assert_eq!(api.calls("unbanChatMember").len(), usize::from(confirmed));
    }
    Ok(())
}

#[tokio::test]
async fn kick_never_releases_a_preexisting_ban_or_an_old_receipt() -> Result<()> {
    for existing in [true, false] {
        let (e, api) = setup().await?;
        policy(&e, "speak", Penalty::Kick).await?;
        enqueue(&e, &e.handle(&update(false), AT).await?).await?;
        assert_eq!(next(&e, AT).await?, "done");
        if existing {
            api.member(42, json!({"status":"kicked"}));
        }
        assert_eq!(
            next(&e, AT + 1).await?,
            if existing { "cancelled" } else { "done" }
        );
        drain(&e, AT + 302).await?;
        assert!(api.calls("unbanChatMember").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn automatic_mute_never_turns_stale_or_invalid_duration_into_permanent_mute() -> Result<()> {
    for seconds in [0, -1, i64::MAX, 366 * 86400] {
        let (e, _) = setup().await?;
        e.db.put_settings(
            &e.scope(CHAT),
            "spam",
            &SpamSettings {
                enabled: true,
                links: true,
                penalty: Penalty::Mute,
                mute_seconds: seconds,
                ..Default::default()
            },
        )
        .await?;
        assert!(e.handle(&update(false), AT).await.is_err());
    }
    let (e, api) = setup().await?;
    e.db.put_settings(
        &e.scope(CHAT),
        "spam",
        &SpamSettings {
            enabled: true,
            links: true,
            penalty: Penalty::Mute,
            mute_seconds: 60,
            ..Default::default()
        },
    )
    .await?;
    enqueue(&e, &e.handle(&update(false), AT).await?).await?;
    assert_eq!(next(&e, AT).await?, "done");
    assert_eq!(next(&e, AT + 21).await?, "cancelled");
    assert!(api.calls("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn automatic_mute_preserves_a_longer_existing_restriction() -> Result<()> {
    let (e, api) = setup().await?;
    policy(&e, "words", Penalty::Mute).await?;
    enqueue(&e, &e.handle(&update(false), AT).await?).await?;
    api.member(
        42,
        json!({"status":"restricted","can_send_messages":false,"until_date":0}),
    );
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("deleteMessage").len(), 1);
    assert!(api.calls("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn fresh_edit_of_old_message_is_eligible_but_queued_old_event_is_not() -> Result<()> {
    for fresh in [false, true] {
        let (e, api) = setup().await?;
        policy(&e, "words", Penalty::Delete).await?;
        let mut event = update(true);
        let msg = event.edited_message.as_mut().unwrap();
        msg.date = AT - 600;
        msg.edit_date = Some(if fresh { AT } else { AT - 400 });
        enqueue(&e, &e.handle(&event, AT).await?).await?;
        drain(&e, AT + 1).await?;
        assert_eq!(api.calls("deleteMessage").len(), usize::from(fresh));
    }
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R47, TODO D7, 違禁詞繁簡) --------------------

/// A member's message breaking every rule set here, in a basic group
/// (`kind` "group") or a supergroup.
fn post_in(kind: &str, id: i64, text: &str) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":kind},"from":{"id":42,"first_name":"Member"},"text":text}}))
    .unwrap()
}
/// The module set to warn first, with `limit` warnings before `action`.
async fn warn_policy(e: &Engine, module: &str, limit: i64, action: Penalty) -> Result<()> {
    let value = match module {
        "words" => serde_json::to_value(WordsSettings {
            enabled: true,
            words: vec!["spam".into()],
            penalty: Penalty::Warn,
            warn_limit: limit,
            warn_action: action,
            notice_after: 0,
            // The group's notice is what these read; the private one has
            // its own test below.
            notify_private: false,
            ..Default::default()
        })?,
        "spam" => serde_json::to_value(SpamSettings {
            enabled: true,
            links: true,
            penalty: Penalty::Warn,
            warn_limit: limit,
            warn_action: action,
            notice_after: 0,
            ..Default::default()
        })?,
        _ => serde_json::to_value(SpeakSettings {
            enabled: true,
            require_username: true,
            penalty: Penalty::Warn,
            warn_limit: limit,
            warn_action: action,
            notice_after: 0,
            ..Default::default()
        })?,
    };
    e.db.put_settings(&e.scope(CHAT), module, &value).await
}
fn methods(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|x| x.method.as_str()).collect()
}
async fn warnings_of(e: &Engine) -> Result<i64> {
    gouer::moderation::warnings::count_at(e, &e.scope(CHAT), 42, AT).await
}

#[tokio::test]
async fn a_basic_group_only_removes_where_a_mute_was_set() -> Result<()> {
    // TODO D7 (09-29): a basic group cannot mute. The mute was cancelled
    // when sent, and at a warning's limit took the notice along with it
    // while the count was already cleared; now it is a removal there, said
    // so, as 色情檢測 has done since 09-28.
    for module in ["words", "spam", "speak"] {
        let (e, api) = setup().await?;
        policy(&e, module, Penalty::Mute).await?;
        let effects = e
            .handle(&post_in("group", 1, "spam https://example.test"), AT)
            .await?;
        assert_eq!(methods(&effects), ["deleteMessage"], "{module}");
        enqueue(&e, &effects).await?;
        assert_eq!(next(&e, AT + 1).await?, "done", "{module}");
        assert_eq!(api.calls("deleteMessage").len(), 1, "{module}");
        assert!(api.calls("restrictChatMember").is_empty(), "{module}");

        let (e, api) = setup().await?;
        warn_policy(&e, module, 2, Penalty::Mute).await?;
        let first = e
            .handle(&post_in("group", 1, "spam https://example.test"), AT)
            .await?;
        assert_eq!(methods(&first), ["deleteMessage", "sendMessage"]);
        assert_eq!(warnings_of(&e).await?, 1, "{module}");
        let effects = e
            .handle(&post_in("group", 2, "spam https://example.test"), AT)
            .await?;
        assert_eq!(
            methods(&effects),
            ["deleteMessage", "sendMessage"],
            "{module}: {effects:?}"
        );
        let said = effects[1].body["text"].as_str().unwrap();
        assert_eq!(
            said,
            "⚠️ 用戶 <a href=\"tg://user?id=42\">Member</a> 已被警告 (2/2)，達到上限，已刪除訊息。",
            "{module}"
        );
        assert_eq!(warnings_of(&e).await?, 0, "{module}");
        enqueue(&e, &effects).await?;
        drain(&e, AT + 1).await?;
        // The removal and the notice both go out; nobody is muted.
        assert_eq!(api.calls("deleteMessage").len(), 1, "{module}");
        assert_eq!(api.calls("sendMessage").len(), 1, "{module}");
        assert!(api.calls("restrictChatMember").is_empty(), "{module}");
        // A supergroup still mutes at the limit, in the same words.
        let (e, _) = setup().await?;
        warn_policy(&e, module, 1, Penalty::Mute).await?;
        let effects = e
            .handle(&post_in("supergroup", 3, "spam https://example.test"), AT)
            .await?;
        assert_eq!(
            methods(&effects),
            ["deleteMessage", "restrictChatMember", "sendMessage"],
            "{module}"
        );
        assert!(
            effects[2].body["text"]
                .as_str()
                .unwrap()
                .ends_with("已被警告 (1/1)，達到上限，已禁言 60 分鐘。"),
            "{module}: {effects:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn automatic_and_reply_warnings_read_alike() -> Result<()> {
    // R47 (09-29): 「⚠️ 用户 X 已被警告 (1/3)。」 as the reference bot
    // writes it, for the rules as for the reply word (tests/warnings.rs),
    // in the deployment's language.
    let (e, _) = setup().await?;
    warn_policy(&e, "words", 3, Penalty::Mute).await?;
    let effects = e.handle(&post_in("supergroup", 1, "spam"), AT).await?;
    assert_eq!(
        effects[1].body["text"],
        "⚠️ 用戶 <a href=\"tg://user?id=42\">Member</a> 已被警告 (1/3)。"
    );
    assert_eq!(effects[1].body["parse_mode"], "HTML");
    Ok(())
}

#[tokio::test]
async fn banned_words_match_in_either_script() -> Result<()> {
    use gouer::{model::Message, moderation::rules::banned_word};
    let said = |text: &str| -> Message {
        serde_json::from_value(json!({"message_id":1,"date":AT,
            "chat":{"id":CHAT,"type":"supergroup"},"text":text}))
        .unwrap()
    };
    let words = |list: &[&str]| WordsSettings {
        enabled: true,
        words: list.iter().map(|w| w.to_string()).collect(),
        ..Default::default()
    };
    // Set in Simplified, typed in Traditional; the other way; mixed.
    for (set, typed) in [
        ("赌博", "來賭博網站"),
        ("賭博", "来赌博网站"),
        ("赌博网站", "賭博网站在這"),
        ("賭博網站", "赌博網站"),
        ("代開發票", "代开发票找我"),
    ] {
        assert_eq!(
            banned_word(&said(typed), &words(&[set])).as_deref(),
            Some(set),
            "{set} / {typed}"
        );
    }
    // Letter case as the group chose; other words still pass.
    assert!(banned_word(&said("CASINO 在這"), &words(&["casino"])).is_some());
    let exact = WordsSettings {
        case_sensitive: true,
        ..words(&["casino"])
    };
    assert!(banned_word(&said("CASINO"), &exact).is_none());
    assert!(banned_word(&said("今天天氣好"), &words(&["赌博"])).is_none());
    // Through a group: 賭博 typed where 赌博 is banned is removed.
    let (e, _) = setup().await?;
    e.db.put_settings(&e.scope(CHAT), "words", &words(&["赌博"]))
        .await?;
    let effects = e
        .handle(&post_in("supergroup", 5, "一起賭博吧"), AT)
        .await?;
    // Removed, and the member told so privately (10-02).
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert_eq!(effects[1].body["chat_id"], 42);
    Ok(())
}

// ---- 10-01 違禁詞警告私訊觸發者 ------------------------------------------

/// 違禁詞 set to warn, with the private notice as a new group has it (on).
async fn words_warn(e: &Engine, limit: i64, private: bool) -> Result<()> {
    let defaults = WordsSettings::default();
    assert!(defaults.notify_private, "on unless a group turns it off");
    e.db.put_settings(
        &e.scope(CHAT),
        "words",
        &WordsSettings {
            enabled: true,
            words: vec!["spam".into()],
            penalty: Penalty::Warn,
            warn_limit: limit,
            notify_private: private,
            ..defaults
        },
    )
    .await
}
fn titled(id: i64) -> Update {
    serde_json::from_value(json!({"update_id":id,"message":{"message_id":id,"date":AT,
        "chat":{"id":CHAT,"type":"supergroup","title":"兔<測>"},
        "from":{"id":42,"first_name":"Member"},"text":"spam"}}))
    .unwrap()
}

#[tokio::test]
async fn a_banned_word_warning_is_also_sent_privately() -> Result<()> {
    let (e, api) = setup().await?;
    words_warn(&e, 2, true).await?;
    let effects = e.handle(&titled(1), AT).await?;
    // The removal, the group's notice as before, then the private one.
    assert_eq!(
        methods(&effects),
        ["deleteMessage", "sendMessage", "sendMessage"]
    );
    assert_eq!(effects[1].body["chat_id"], CHAT);
    assert_eq!(
        effects[1].body["text"],
        "⚠️ 用戶 <a href=\"tg://user?id=42\">Member</a> 已被警告 (1/2)。"
    );
    assert_eq!(effects[2].body["chat_id"], 42);
    assert_eq!(
        effects[2].body["text"],
        "⚠️ 你在「兔&lt;測&gt;」發送的訊息含有違禁詞，已被刪除，你被警告了 (1/2)。"
    );
    enqueue(&e, &effects).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("sendMessage").len(), 2);
    // At the limit the private notice says what followed, as the group's.
    let effects = e.handle(&titled(2), AT).await?;
    assert_eq!(
        methods(&effects),
        [
            "deleteMessage",
            "restrictChatMember",
            "sendMessage",
            "sendMessage"
        ]
    );
    assert_eq!(effects[3].body["chat_id"], 42);
    assert_eq!(
        effects[3].body["text"],
        "⚠️ 你在「兔&lt;測&gt;」發送的訊息含有違禁詞，已被刪除，你被警告了 (2/2)，達到上限，已禁言 60 分鐘。"
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_private_warning_is_given_up() -> Result<()> {
    // The member never opened the bot, or blocked it: the private notice
    // fails once and nothing replaces it; the removal, the count and the
    // group's notice stand.
    let (e, api) = setup().await?;
    *api.private_refused.lock().unwrap() = true;
    words_warn(&e, 3, true).await?;
    let effects = e.handle(&titled(1), AT).await?;
    enqueue(&e, &effects).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("deleteMessage").len(), 1);
    let sent = api.calls("sendMessage");
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0]["chat_id"], CHAT);
    assert_eq!(sent[1]["chat_id"], 42);
    assert_eq!(warnings_of(&e).await?, 1);
    let states: Vec<(i64, String)> = sqlx::query_as(
        &e.db
            .sql("SELECT chat_id,state FROM jobs WHERE tenant=? ORDER BY id"),
    )
    .bind(&e.tenant)
    .fetch_all(&e.db.pool)
    .await?;
    assert!(
        states.contains(&(42, "failed".to_owned())),
        "failed once, not left pending: {states:?}"
    );
    assert!(
        states
            .iter()
            .all(|(chat, state)| *chat == 42 || state != "failed"),
        "{states:?}"
    );
    // Nothing is left to retry later.
    drain(&e, AT + 3600).await?;
    assert_eq!(api.calls("sendMessage").len(), 2);
    Ok(())
}

/// 違禁詞 with `penalty`, the private notice on, in a titled group.
async fn words_penalty(e: &Engine, penalty: Penalty) -> Result<()> {
    e.db.put_settings(
        &e.scope(CHAT),
        "words",
        &WordsSettings {
            enabled: true,
            words: vec!["spam".into()],
            penalty,
            ..Default::default()
        },
    )
    .await
}

#[tokio::test]
async fn every_banned_word_penalty_is_told_privately() -> Result<()> {
    // 10-02 (兔子村, the penalty set to 禁言): the muted member heard
    // nothing, since only a warning was told. Now whatever the penalty; the
    // group gets no notice for these, as before.
    const HEAD: &str = "⚠️ 你在「兔&lt;測&gt;」發送的訊息含有違禁詞，已被刪除";
    for (penalty, actions, tail) in [
        (Penalty::Delete, 1, "。"),
        (Penalty::Mute, 2, "，你已被禁言 60 分鐘。"),
        (Penalty::Kick, 3, "，你已被踢出。"),
        (Penalty::Ban, 2, "，你已被踢出並封禁。"),
    ] {
        let (e, _) = setup().await?;
        words_penalty(&e, penalty.clone()).await?;
        let effects = e.handle(&titled(1), AT).await?;
        assert_eq!(effects.len(), actions + 1, "{penalty:?}: {effects:?}");
        let notice = effects.last().unwrap();
        assert_eq!(notice.method, "sendMessage", "{penalty:?}");
        assert_eq!(notice.body["chat_id"], 42, "{penalty:?}");
        assert_eq!(
            notice.body["text"].as_str().unwrap(),
            format!("{HEAD}{tail}"),
            "{penalty:?}"
        );
        // Nothing is said in the group.
        assert!(
            effects[..actions].iter().all(|e| e.method != "sendMessage"),
            "{penalty:?}"
        );
    }
    // Sent after the mute went through.
    let (e, api) = setup().await?;
    words_penalty(&e, Penalty::Mute).await?;
    enqueue(&e, &e.handle(&titled(1), AT).await?).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("restrictChatMember").len(), 1);
    let sent = api.calls("sendMessage");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["chat_id"], 42);
    // A refused private chat: the removal and the mute stand, nothing else.
    let (e, api) = setup().await?;
    *api.private_refused.lock().unwrap() = true;
    words_penalty(&e, Penalty::Mute).await?;
    enqueue(&e, &e.handle(&titled(1), AT).await?).await?;
    drain(&e, AT + 1).await?;
    assert_eq!(api.calls("deleteMessage").len(), 1);
    assert_eq!(api.calls("restrictChatMember").len(), 1);
    assert_eq!(api.calls("sendMessage").len(), 1);
    drain(&e, AT + 3600).await?;
    assert_eq!(api.calls("sendMessage").len(), 1);
    // A basic group cannot mute: only the removal, and said so.
    let (e, _) = setup().await?;
    words_penalty(&e, Penalty::Mute).await?;
    let effects = e.handle(&post_in("group", 1, "spam"), AT).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert_eq!(
        effects[1].body["text"],
        "⚠️ 你在「群組」發送的訊息含有違禁詞，已被刪除。"
    );
    Ok(())
}

#[tokio::test]
async fn the_private_notice_is_for_banned_words_only() -> Result<()> {
    // Switched off: the group's notice alone, as before 10-01.
    let (e, _) = setup().await?;
    words_warn(&e, 3, false).await?;
    let effects = e.handle(&titled(1), AT).await?;
    assert_eq!(methods(&effects), ["deleteMessage", "sendMessage"]);
    assert_eq!(effects[1].body["chat_id"], CHAT);
    // Switched off, another penalty: nothing is sent at all.
    let (e, _) = setup().await?;
    policy(&e, "words", Penalty::Delete).await?;
    assert_eq!(
        methods(&e.handle(&update(false), AT).await?),
        ["deleteMessage"]
    );
    // 反垃圾 and 發言資格 tell nobody privately, warning or not.
    for module in ["spam", "speak"] {
        let (e, _) = setup().await?;
        warn_policy(&e, module, 3, Penalty::Mute).await?;
        let effects = e
            .handle(&post_in("supergroup", 1, "https://example.test"), AT)
            .await?;
        assert_eq!(
            methods(&effects),
            ["deleteMessage", "sendMessage"],
            "{module}"
        );
        assert_eq!(effects[1].body["chat_id"], CHAT, "{module}");
        let (e, _) = setup().await?;
        policy(&e, module, Penalty::Mute).await?;
        let effects = e
            .handle(&post_in("supergroup", 1, "https://example.test"), AT)
            .await?;
        assert_eq!(
            methods(&effects),
            ["deleteMessage", "restrictChatMember"],
            "{module}"
        );
    }
    Ok(())
}
