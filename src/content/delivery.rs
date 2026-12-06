//! Save a successful platform response before applying transactional local follow-ups.
use super::welcome;
use crate::{
    db::{Database, Job},
    model::{Effect, Scope},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Any, Transaction};

pub const MAX_DELETE_DELAY: i64 = 172_740;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterSend {
    pub delete_after: i64,
    pub welcome: bool,
    pub delete_previous: bool,
    pub pin: bool,
    pub record_slot: String,
    pub unpin_slot: String,
    pub delete_slot: String,
    pub welcome_user: Option<i64>,
    pub visit: String,
    pub verification: Option<(i64, String)>,
    pub reaction_test: String,
    /// Private-chat single screen (D6): this menu becomes the chat's one screen;
    /// once it lands, the previous screen and any hint are deleted.
    #[serde(default)]
    pub screen: bool,
    /// A transient hint (input mistakes, errors): replaced by the next hint and
    /// deleted when the next screen lands.
    #[serde(default)]
    pub hint: bool,
    /// Delete-previous for any repeating message (keyword replies): the slot
    /// keeps the newest; the older of the two is deleted, like the welcome.
    #[serde(default)]
    pub replace_slot: String,
    /// Seconds after this one lands that `replace_slot`'s older message is
    /// deleted (10-03, scheduled posts; 0: at once).
    #[serde(default)]
    pub replace_delay: i64,
    /// Pin without notifying members (scheduled posts repeat).
    #[serde(default)]
    pub pin_quietly: bool,
}
impl AfterSend {
    pub fn attach(&self, effect: &mut Effect) -> Result<()> {
        if !(0..=MAX_DELETE_DELAY).contains(&self.delete_after)
            || !(0..=MAX_DELETE_DELAY).contains(&self.replace_delay)
        {
            bail!("清理延遲須小於 48 小時，並保留一分鐘執行時間。");
        }
        effect.body["_after_send"] = serde_json::to_value(self)?;
        Ok(())
    }
}
fn finish_id(tenant: &str, source: &str) -> String {
    let hash = Sha256::digest(format!("{tenant}:{source}"));
    format!(
        "delivery:{}",
        hash[..24]
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    )
}
fn child_id(tenant: &str, source: &str, kind: &str) -> String {
    let hash = Sha256::digest(format!("{tenant}:{source}:{kind}"));
    format!(
        "after:{}",
        hash[..24]
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    )
}
pub async fn received(db: &Database, job: &Job, response: &Value, at: i64) -> Result<()> {
    received_at_ms(db, job, response, at * 1000).await
}
pub async fn received_at_ms(db: &Database, job: &Job, response: &Value, millis: i64) -> Result<()> {
    let at = millis / 1000;
    let mut tx = db.pool.begin().await?;
    let changed=sqlx::query(&db.sql("UPDATE jobs SET result=?,state='delivered',lease_until=0 WHERE id=? AND tenant=? AND state IN ('running','uncertain') AND attempts=?"))
        .bind(serde_json::to_string(&json!({"response":response,"received_at":at,"received_at_ms":millis}))?).bind(&job.id).bind(&job.tenant).bind(job.attempts).execute(&mut *tx).await?;
    if changed.rows_affected() == 1 {
        db.enqueue_tx(
            &mut tx,
            &finish_id(&job.tenant, &job.id),
            &job.tenant,
            job.chat,
            "delivery_finish",
            &json!({"source":job.id}),
            at,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
async fn queue(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    source: &str,
    kind: &str,
    effect: &Effect,
    at: i64,
) -> Result<()> {
    db.enqueue_tx(
        tx,
        &child_id(&scope.tenant, source, kind),
        &scope.tenant,
        effect.body["chat_id"].as_i64().unwrap_or(scope.chat),
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await
}
pub async fn delete_later(db: &Database, scope: &Scope, message: i64, at: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    delete_tx(db, &mut tx, scope, message, at).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn delete_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    message: i64,
    at: i64,
) -> Result<()> {
    // One deletion per message even when delayed and delete-previous rules overlap.
    let source = format!("delete:{}:{message}", scope.chat);
    queue(
        db,
        tx,
        scope,
        &source,
        "delete",
        &Effect::new(
            "deleteMessages",
            json!({"chat_id":scope.chat,"message_ids":[message]}),
        ),
        at,
    )
    .await?;
    sqlx::query(
        &db.sql(
            "UPDATE jobs SET due_at=? WHERE id=? AND tenant=? AND state='pending' AND due_at>?",
        ),
    )
    .bind(at)
    .bind(child_id(&scope.tenant, &source, "delete"))
    .bind(&scope.tenant)
    .bind(at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
/// Whether `delete_later` has `message` going by now (link blocking,
/// cleanup at once), rather than later by a timer (訪客機器人補刪 10-06).
pub async fn removal_due(db: &Database, scope: &Scope, message: i64, at: i64) -> Result<bool> {
    let source = format!("delete:{}:{message}", scope.chat);
    let found: Option<(String, i64)> =
        sqlx::query_as(&db.sql("SELECT state,due_at FROM jobs WHERE tenant=? AND id=?"))
            .bind(&scope.tenant)
            .bind(child_id(&scope.tenant, &source, "delete"))
            .fetch_optional(&db.pool)
            .await?;
    Ok(found.is_some_and(|(state, due)| state != "cancelled" && due <= at))
}
/// Put `message` in a slot unconditionally (the last delivered wins) and return
/// what it held. Screens need this: a click on an older menu makes that menu
/// the current screen.
async fn replace_slot(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    key: &str,
    message: i64,
    at: i64,
) -> Result<i64> {
    sqlx::query(&db.sql("INSERT OR IGNORE INTO message_slots (tenant,chat_id,slot,message_id,sent_at) VALUES (?,?,?,0,0)"))
        .bind(&scope.tenant).bind(scope.chat).bind(key).execute(&mut **tx).await?;
    sqlx::query(
        &db.sql("UPDATE message_slots SET sent_at=sent_at WHERE tenant=? AND chat_id=? AND slot=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(key)
    .execute(&mut **tx)
    .await?;
    let old: i64 = sqlx::query_scalar(
        &db.sql("SELECT message_id FROM message_slots WHERE tenant=? AND chat_id=? AND slot=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(key)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(&db.sql(
        "UPDATE message_slots SET message_id=?,sent_at=? WHERE tenant=? AND chat_id=? AND slot=?",
    ))
    .bind(message)
    .bind(at)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(key)
    .execute(&mut **tx)
    .await?;
    Ok(old)
}
async fn slot(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    key: &str,
    message: i64,
    at: i64,
) -> Result<(i64, i64)> {
    sqlx::query(&db.sql("INSERT OR IGNORE INTO message_slots (tenant,chat_id,slot,message_id,sent_at) VALUES (?,?,?,0,0)"))
        .bind(&scope.tenant).bind(scope.chat).bind(key).execute(&mut **tx).await?;
    sqlx::query(
        &db.sql("UPDATE message_slots SET sent_at=sent_at WHERE tenant=? AND chat_id=? AND slot=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(key)
    .execute(&mut **tx)
    .await?;
    let old: (i64, i64) = sqlx::query_as(&db.sql(
        "SELECT message_id,sent_at FROM message_slots WHERE tenant=? AND chat_id=? AND slot=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(key)
    .fetch_one(&mut **tx)
    .await?;
    if (at, message) > (old.1, old.0) {
        sqlx::query(&db.sql("UPDATE message_slots SET message_id=?,sent_at=? WHERE tenant=? AND chat_id=? AND slot=?"))
            .bind(message).bind(at).bind(&scope.tenant).bind(scope.chat).bind(key).execute(&mut **tx).await?;
    }
    Ok(old)
}

pub async fn finish(db: &Database, tenant: &str, source: &str, at: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    let changed = sqlx::query(
        &db.sql("UPDATE jobs SET lease_until=0 WHERE tenant=? AND id=? AND state='delivered'"),
    )
    .bind(tenant)
    .bind(source)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    let (chat, body, result): (i64, String, String) =
        sqlx::query_as(&db.sql("SELECT chat_id,body,result FROM jobs WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(source)
            .fetch_one(&mut *tx)
            .await?;
    let scope = Scope {
        tenant: tenant.into(),
        chat,
    };
    let effect: Effect = serde_json::from_str(&body)?;
    let saved: Value = serde_json::from_str(&result)?;
    let response = &saved["response"];
    if (effect.body.get("_group_transition").is_some()
        || effect.body.get("_manual_moderation").is_some()
        || effect.body.get("_automatic_moderation").is_some())
        && response != true
    {
        sqlx::query(&db.sql("UPDATE jobs SET state='uncertain',lease_until=0,last_error='moderation receipt is not true; manual review required' WHERE tenant=? AND id=?"))
            .bind(tenant).bind(source).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(());
    }

    let delivered_at = saved["received_at"]
        .as_i64()
        .context("missing delivery timestamp")?;
    let hook: AfterSend =
        serde_json::from_value(effect.body.get("_after_send").cloned().unwrap_or(json!({})))?;
    if hook.welcome
        || hook.pin
        || hook.delete_after > 0
        || !hook.record_slot.is_empty()
        || !hook.reaction_test.is_empty()
        || hook.screen
        || hook.hint
        || !hook.replace_slot.is_empty()
    {
        let Some(message) = response["message_id"].as_i64().filter(|id| *id > 0) else {
            // Keep the successful receipt for review. Retrying the send cannot repair it.
            sqlx::query(&db.sql("UPDATE jobs SET state='failed',lease_until=0,last_error='confirmed receipt missing message id; manual review required' WHERE tenant=? AND id=?"))
                .bind(tenant).bind(source).execute(&mut *tx).await?;
            sqlx::query(
                &db.sql("UPDATE jobs SET state='done',lease_until=0 WHERE tenant=? AND id=?"),
            )
            .bind(tenant)
            .bind(finish_id(tenant, source))
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(());
        };
        let sent_at = response["date"].as_i64().unwrap_or(delivered_at);
        if !hook.reaction_test.is_empty() {
            crate::moderation::reaction::activate_tx(
                db,
                &mut tx,
                &scope,
                &hook.reaction_test,
                message,
                saved["received_at_ms"]
                    .as_i64()
                    .unwrap_or(delivered_at * 1000),
            )
            .await?;
        }
        if hook.welcome {
            let (previous, previous_at) =
                slot(db, &mut tx, &scope, "welcome", message, sent_at).await?;
            if hook.delete_previous && previous > 0 && previous != message {
                let obsolete = if (sent_at, message) > (previous_at, previous) {
                    previous
                } else {
                    message
                };
                delete_tx(db, &mut tx, &scope, obsolete, at).await?;
            }
        }
        if hook.screen {
            // The newest screen stays; the one it replaces and any hint go.
            let previous = replace_slot(db, &mut tx, &scope, "screen", message, sent_at).await?;
            if previous > 0 && previous != message {
                delete_tx(db, &mut tx, &scope, previous, at).await?;
            }
            let hint = replace_slot(db, &mut tx, &scope, "hint", 0, 0).await?;
            if hint > 0 && hint != message {
                delete_tx(db, &mut tx, &scope, hint, at).await?;
            }
        }
        if !hook.replace_slot.is_empty() {
            let (previous, previous_at) =
                slot(db, &mut tx, &scope, &hook.replace_slot, message, sent_at).await?;
            if previous > 0 && previous != message {
                let obsolete = if (sent_at, message) > (previous_at, previous) {
                    previous
                } else {
                    message
                };
                let due = if hook.replace_delay > 0 {
                    delivered_at + hook.replace_delay
                } else {
                    at
                };
                delete_tx(db, &mut tx, &scope, obsolete, due).await?;
            }
        }
        if hook.hint {
            let previous = replace_slot(db, &mut tx, &scope, "hint", message, sent_at).await?;
            if previous > 0 && previous != message {
                delete_tx(db, &mut tx, &scope, previous, at).await?;
            }
        }
        if hook.delete_after > 0 {
            delete_tx(
                db,
                &mut tx,
                &scope,
                message,
                delivered_at + hook.delete_after,
            )
            .await?;
        }
        if !hook.record_slot.is_empty() {
            slot(db, &mut tx, &scope, &hook.record_slot, message, sent_at).await?;
        }
        if hook.pin {
            let mut pin = Effect::new(
                "pinChatMessage",
                json!({"chat_id":chat,"message_id":message,"disable_notification":hook.pin_quietly}),
            );
            if let Some(guard) = effect.body.get("_lottery_state") {
                pin.body["_lottery_state"] = guard.clone();
            }
            queue(db, &mut tx, &scope, source, "pin", &pin, at).await?;
        }
    }
    if !hook.unpin_slot.is_empty() {
        let prior: Option<i64> = sqlx::query_scalar(
            &db.sql("SELECT message_id FROM message_slots WHERE tenant=? AND chat_id=? AND slot=?"),
        )
        .bind(tenant)
        .bind(chat)
        .bind(&hook.unpin_slot)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(message) = prior.filter(|id| *id > 0) {
            queue(
                db,
                &mut tx,
                &scope,
                source,
                "unpin",
                &Effect::new(
                    "unpinChatMessage",
                    json!({"chat_id":chat,"message_id":message}),
                ),
                at,
            )
            .await?;
        }
    }
    if !hook.delete_slot.is_empty() {
        let previous: Option<(i64, i64)> = sqlx::query_as(
            &db.sql("SELECT chat_id,message_id FROM message_slots WHERE tenant=? AND slot=?"),
        )
        .bind(tenant)
        .bind(&hook.delete_slot)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((chat, message)) = previous.filter(|(_, id)| *id > 0) {
            delete_tx(
                db,
                &mut tx,
                &Scope {
                    tenant: tenant.into(),
                    chat,
                },
                message,
                at,
            )
            .await?;
        }
    }
    if effect.body.get("_group_transition").is_some() {
        super::group::delivered_tx(db, &mut tx, &scope, source, &effect, at).await?;
    }
    if let Some(closed) = effect.body.get("_group_closed") {
        db.edit_settings_tx(&mut tx, &scope, "group_state", |mut value| {
            if !value.is_object() {
                value = json!({});
            }
            value["closed"] = closed.clone();
            Ok(value)
        })
        .await?;
    }
    if let Some((user, nonce)) = &hook.verification {
        sqlx::query(&db.sql("UPDATE verifications SET expires_at=expires_at WHERE tenant=? AND chat_id=? AND user_id=?"))
            .bind(tenant).bind(chat).bind(user).execute(&mut *tx).await?;
        let row:Option<String>=sqlx::query_scalar(&db.sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=? AND state='passed'"))
            .bind(tenant).bind(chat).bind(user).fetch_optional(&mut *tx).await?;
        if let Some(body) = row {
            let challenge: crate::moderation::auth::Challenge = serde_json::from_str(&body)?;
            if challenge.nonce == *nonce {
                sqlx::query(&db.sql("UPDATE verifications SET state='released' WHERE tenant=? AND chat_id=? AND user_id=? AND state='passed'"))
                    .bind(tenant).bind(chat).bind(user).execute(&mut *tx).await?;
            }
        }
    }
    if let Some(user) = hook.welcome_user {
        welcome::ready_tx(db, &mut tx, &scope, user, &hook.visit, at).await?;
    }
    // 防洪排隊: the members a queue notice named, or asked, have their time
    // from its arrival.
    if let Some(marker) = effect.body.get("_floodgate") {
        crate::floodgate::delivered_tx(db, &mut tx, tenant, marker, delivered_at).await?;
    }
    // 群內廣告: a sent ad becomes the group's (and is pinned next); an edit
    // or a pin is recorded.
    if let Some(guard) = effect.body.get("_group_ad") {
        super::groupad::delivered_tx(db, &mut tx, &scope, guard, response, at).await?;
    }
    sqlx::query(
        &db.sql("UPDATE jobs SET state='done',last_error='',lease_until=0 WHERE tenant=? AND id=?"),
    )
    .bind(tenant)
    .bind(source)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        &db.sql("UPDATE jobs SET state='done',last_error='',lease_until=0 WHERE tenant=? AND id=?"),
    )
    .bind(tenant)
    .bind(finish_id(tenant, source))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
