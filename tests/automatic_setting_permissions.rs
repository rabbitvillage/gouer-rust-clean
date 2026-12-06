use anyhow::Result;
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
        settings,
    },
    db::Database,
    model::{Scope, Update},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CHAT: i64 = -1001;
const AT: i64 = 1_800_000_000;
type PolicyChange = (Database, Scope, String, Value);
#[derive(Default)]
struct Api {
    members: Mutex<HashMap<i64, Value>>,
    kind: Mutex<Option<String>>,
    unavailable: Mutex<bool>,
    change_on_bot_read: Mutex<Option<PolicyChange>>,
    calls: Mutex<Vec<String>>,
}
impl Api {
    fn rights(&self, user: i64, delete: bool, restrict: bool) {
        self.members.lock().unwrap().insert(
            user,
            json!({
                "status":"administrator", "can_delete_messages":delete,
                "can_restrict_members":restrict
            }),
        );
    }
    fn assert_read_only(&self) {
        assert!(
            self.calls
                .lock()
                .unwrap()
                .iter()
                .all(|m| m.starts_with("get"))
        );
    }
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls.lock().unwrap().push(method.into());
        if method == "getChatMember" && body["user_id"] == 99 {
            let change = self.change_on_bot_read.lock().unwrap().take();
            if let Some((db, scope, module, patch)) = change {
                db.edit_settings(&scope, &module, |mut value| {
                    for (k, v) in patch.as_object().unwrap() {
                        value[k] = v.clone();
                    }
                    Ok(value)
                })
                .await
                .unwrap();
            }
            if *self.unavailable.lock().unwrap() {
                return Err(ApiError::Transport);
            }
        }
        Ok(match method {
            "getChatMember" => self.members.lock().unwrap()
                .get(&body["user_id"].as_i64().unwrap()).cloned()
                .unwrap_or_else(|| if body["user_id"] == 1 {
                    json!({"status":"creator"})
                } else {
                    json!({"status":"administrator","can_delete_messages":true,"can_restrict_members":true})
                }),
            "getChat" => json!({"id":CHAT,"type":self.kind.lock().unwrap().as_deref().unwrap_or("supergroup")}),
            _ => panic!("unexpected platform method: {method}"),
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
        panic!("settings must not upload anything")
    }
}
/// The bot's owner (GOUER_OWNER_USERS) in this test binary: who operates the
/// bot comes from the bot's owners (人群權限分組, 10-10).
fn bot_owner() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| unsafe { std::env::set_var("GOUER_OWNER_USERS", "1") });
}
/// The administrator 2 is on the group's 授權名單 (1.1): they act with the
/// bot's rights, whatever their own.
async fn setup() -> Result<(Engine, Arc<Api>)> {
    bot_owner();
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into());
    let db = Database::connect(&url).await?;
    db.migrate().await?;
    let api = Arc::new(Api::default());
    let e = (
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
    );
    gouer::bot::operators::add(&e.0.db, &e.0.tenant, 2, 1, AT).await?;
    Ok(e)
}
fn callback(data: &str, actor: i64) -> Update {
    serde_json::from_value(json!({"update_id":1,"callback_query":{
        "id":"callback", "from":{"id":actor,"first_name":"Admin"}, "data":data,
        "message":{"message_id":1,"date":AT,"chat":{"id":actor,"type":"private"}}
    }}))
    .unwrap()
}
fn input(text: &str) -> Update {
    serde_json::from_value(json!({"update_id":2,"message":{
        "message_id":2,"date":AT,"chat":{"id":2,"type":"private"},
        "from":{"id":2,"first_name":"Admin"},"text":text
    }}))
    .unwrap()
}
async fn policy(e: &Engine, module: &str, enabled: bool, penalty: &str) -> Result<()> {
    let mut value = settings::defaults(module)?;
    value["enabled"] = json!(enabled);
    value["penalty"] = json!(penalty);
    e.db.put_settings(&e.scope(CHAT), module, &value).await
}
async fn snapshot(e: &Engine, module: &str) -> Result<(Value, i64)> {
    e.db.settings_snapshot(&e.scope(CHAT), module).await
}
async fn denied_unchanged(e: &Engine, module: &str, update: &Update) -> Result<()> {
    let before = snapshot(e, module).await?;
    let error = e.handle(update, AT).await.unwrap_err();
    for language in ["zh-TW", "zh-CN", "en"] {
        assert!(
            gouer::bot::editor::error_text(&error, language).is_some(),
            "expected an immediate user-facing error, not a generic retry: {error}"
        );
    }
    assert_eq!(snapshot(e, module).await?, before);
    Ok(())
}

#[tokio::test]
async fn enabling_each_module_requires_the_bots_delete_right_only() -> Result<()> {
    // 1.1: someone on 授權名單 acts with the bot's rights, whatever their own.
    for module in ["words", "spam", "speak"] {
        let (e, api) = setup().await?;
        api.rights(99, false, true);
        denied_unchanged(
            &e,
            module,
            &callback(&format!("f:{CHAT}:{module}:enabled"), 2),
        )
        .await?;
        assert_eq!(snapshot(&e, module).await?, (Value::Null, 0));
        api.assert_read_only();
        let (e, api) = setup().await?;
        api.rights(2, false, false);
        e.handle(&callback(&format!("f:{CHAT}:{module}:enabled"), 2), AT)
            .await?;
        assert_eq!(snapshot(&e, module).await?.0["enabled"], true);
        api.assert_read_only();
    }
    Ok(())
}

#[tokio::test]
async fn every_penalty_uses_the_matching_bot_permission() -> Result<()> {
    for module in ["words", "spam", "speak"] {
        for penalty in ["delete", "mute", "kick", "ban"] {
            let (e, api) = setup().await?;
            policy(&e, module, false, penalty).await?;
            // The listed administrator's own rights do not matter (1.1).
            api.rights(2, false, false);
            api.rights(99, true, false);
            let update = callback(&format!("f:{CHAT}:{module}:enabled"), 2);
            if penalty == "delete" {
                e.handle(&update, AT).await?;
            } else {
                denied_unchanged(&e, module, &update).await?;
                api.rights(99, true, true);
                e.handle(&update, AT).await?;
            }
            assert_eq!(snapshot(&e, module).await?.0["enabled"], true);
            api.assert_read_only();
        }
    }
    Ok(())
}

#[tokio::test]
async fn active_policy_buttons_and_private_input_cannot_bypass_lost_permissions() -> Result<()> {
    let (e, api) = setup().await?;
    policy(&e, "words", true, "delete").await?;
    api.rights(99, true, false);
    denied_unchanged(
        &e,
        "words",
        &callback(&format!("s:{CHAT}:words:penalty:ban"), 2),
    )
    .await?;
    e.handle(&callback(&format!("f:{CHAT}:words:words"), 2), AT)
        .await?;
    api.rights(99, false, false);
    denied_unchanged(&e, "words", &input("new forbidden word")).await?;
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_some());
    // Taken off 授權名單 (1.1): the open input is refused too.
    gouer::bot::operators::remove(&e.db, &e.tenant, 2).await?;
    api.rights(99, true, false);
    denied_unchanged(&e, "words", &input("new forbidden word")).await?;
    gouer::bot::operators::add(&e.db, &e.tenant, 2, 1, AT).await?;
    e.handle(&input("new forbidden word"), AT).await?;
    assert_eq!(
        snapshot(&e, "words").await?.0["words"],
        json!(["new forbidden word"])
    );
    assert!(settings::session(&e.db, &e.tenant, 2, AT).await?.is_none());
    api.assert_read_only();
    Ok(())
}

#[tokio::test]
async fn disabling_and_inactive_edits_survive_bot_demotion_or_lookup_failure() -> Result<()> {
    for unavailable in [false, true] {
        for module in ["words", "spam", "speak"] {
            let (e, api) = setup().await?;
            policy(&e, module, true, "ban").await?;
            api.rights(2, false, false);
            api.members
                .lock()
                .unwrap()
                .insert(99, json!({"status":"member"}));
            *api.unavailable.lock().unwrap() = unavailable;
            let toggle = callback(&format!("f:{CHAT}:{module}:enabled"), 2);
            e.handle(&toggle, AT).await?;
            e.handle(&callback(&format!("s:{CHAT}:{module}:penalty:mute"), 2), AT)
                .await?;
            let saved = snapshot(&e, module).await?.0;
            assert_eq!(saved["enabled"], false);
            assert_eq!(saved["penalty"], "mute");
            denied_unchanged(&e, module, &toggle).await?;
            api.assert_read_only();
        }
    }
    Ok(())
}

#[tokio::test]
async fn group_kind_and_owner_privileges_do_not_bypass_platform_requirements() -> Result<()> {
    for (kind, penalty, permitted) in [
        ("supergroup", "mute", true),
        ("group", "mute", false),
        ("group", "kick", true),
        ("group", "delete", true),
        ("channel", "delete", false),
        ("private", "delete", false),
        ("unknown", "delete", false),
    ] {
        let (e, api) = setup().await?;
        policy(&e, "speak", false, penalty).await?;
        *api.kind.lock().unwrap() = Some(kind.into());
        let update = callback(&format!("f:{CHAT}:speak:enabled"), 1);
        if permitted {
            e.handle(&update, AT).await?;
        } else {
            denied_unchanged(&e, "speak", &update).await?;
        }
        api.assert_read_only();
    }
    let (e, api) = setup().await?;
    api.rights(99, false, false);
    denied_unchanged(
        &e,
        "speak",
        &callback(&format!("f:{CHAT}:speak:enabled"), 1),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn policy_changed_during_lookup_is_checked_inside_the_settings_transaction() -> Result<()> {
    for was_enabled in [false, true] {
        let (e, api) = setup().await?;
        policy(&e, "spam", was_enabled, "delete").await?;
        // The bot may delete but not restrict: the ban committed meanwhile
        // is what the check inside the transaction refuses.
        api.rights(99, true, false);
        let before = snapshot(&e, "spam").await?;
        *api.change_on_bot_read.lock().unwrap() = Some((
            e.db.clone(),
            e.scope(CHAT),
            "spam".into(),
            json!({"enabled":true,"penalty":"ban"}),
        ));
        assert!(
            e.handle(&callback(&format!("f:{CHAT}:spam:links"), 2), AT)
                .await
                .is_err()
        );
        let after = snapshot(&e, "spam").await?;
        assert_eq!(after.0["penalty"], "ban");
        assert_eq!(after.0["enabled"], true);
        assert_eq!(after.0["links"], before.0["links"]);
        assert_eq!(
            after.1,
            before.1 + 1,
            "only the concurrent edit should commit"
        );
        api.assert_read_only();
    }
    Ok(())
}

#[tokio::test]
async fn spam_mute_duration_is_editable_with_safe_boundaries() -> Result<()> {
    let (e, api) = setup().await?;
    policy(&e, "spam", true, "mute").await?;
    for seconds in [60, 365 * 86400] {
        e.handle(&callback(&format!("f:{CHAT}:spam:mute_seconds"), 2), AT)
            .await?;
        for invalid in ["0", "59", "31536001", "-1", "forever"] {
            denied_unchanged(&e, "spam", &input(invalid)).await?;
        }
        e.handle(&input(&seconds.to_string()), AT).await?;
        assert_eq!(snapshot(&e, "spam").await?.0["mute_seconds"], seconds);
    }
    api.assert_read_only();
    Ok(())
}

#[tokio::test]
async fn invalid_stored_mute_time_blocks_enable_but_still_allows_disable_and_repair() -> Result<()>
{
    let (e, api) = setup().await?;
    policy(&e, "spam", false, "mute").await?;
    e.db.edit_settings(&e.scope(CHAT), "spam", |mut value| {
        value["mute_seconds"] = json!(0);
        Ok(value)
    })
    .await?;
    let toggle = callback(&format!("f:{CHAT}:spam:enabled"), 2);
    denied_unchanged(&e, "spam", &toggle).await?;
    e.db.edit_settings(&e.scope(CHAT), "spam", |mut value| {
        value["enabled"] = json!(true);
        Ok(value)
    })
    .await?;
    e.handle(&toggle, AT).await?;
    e.handle(&callback(&format!("f:{CHAT}:spam:mute_seconds"), 2), AT)
        .await?;
    e.handle(&input("600"), AT).await?;
    e.handle(&toggle, AT).await?;
    assert_eq!(snapshot(&e, "spam").await?.0["enabled"], true);
    assert_eq!(snapshot(&e, "spam").await?.0["mute_seconds"], 600);
    api.assert_read_only();
    Ok(())
}
