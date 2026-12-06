//! Archive before acknowledging platform events. Capture never invokes the engine.
use crate::{
    bot::api::BotApi,
    db::{Database, now, now_millis},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;
use std::collections::BTreeMap;

pub async fn bind_bot(db: &Database, tenant: &str, bot: i64) -> Result<()> {
    ensure!(bot > 0, "invalid bot identity");
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO bot_sources (tenant,bot_id) VALUES (?,?)"))
        .bind(tenant)
        .bind(bot)
        .execute(&mut *tx)
        .await?;
    let actual: Option<i64> =
        sqlx::query_scalar(&db.sql("SELECT bot_id FROM bot_sources WHERE tenant=?"))
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await?;
    ensure!(
        actual == Some(bot),
        "database bot identity differs; use the existing tenant and bot configuration"
    );
    tx.commit().await?;
    Ok(())
}

/// Blank what a message update's sender typed (its text or caption), as
/// kept for a secret such as the owners' AI key (`Engine::redact_typed`).
/// Whether anything was blanked.
pub fn redact(update: &mut Value) -> bool {
    let mut blanked = false;
    for field in ["text", "caption"] {
        if let Some(value) = update["message"].get_mut(field)
            && *value != json!(REDACTED)
        {
            *value = json!(REDACTED);
            blanked = true;
        }
    }
    blanked
}
/// What a blanked text or caption reads.
pub const REDACTED: &str = "[redacted]";

pub async fn offset(db: &Database, tenant: &str) -> Result<i64> {
    sqlx::query_scalar(&db.sql("SELECT update_offset FROM bot_sources WHERE tenant=?"))
        .bind(tenant)
        .fetch_one(&db.pool)
        .await
        .context("bot identity must be bound before polling")
}

/// Validate the entire batch before writes; unknown fields remain in the raw JSON.
/// A transaction commits the archive and cursor together, before the next API call.
pub async fn capture_batch(
    db: &Database,
    tenant: &str,
    batch: &Value,
    received_ms: i64,
) -> Result<usize> {
    store_batch(db, tenant, batch, received_ms, None).await
}

pub async fn store_batch(
    db: &Database,
    tenant: &str,
    batch: &Value,
    received_ms: i64,
    access: Option<&crate::access::Access>,
) -> Result<usize> {
    let events = batch.as_array().context("invalid updates batch")?;
    ensure!(events.len() <= 100, "oversized updates batch");
    let mut checked = BTreeMap::new();
    for event in events {
        let id = event["update_id"].as_i64().context("missing update id")?;
        ensure!((0..i64::MAX).contains(&id), "invalid update id");
        if let Some(previous) = checked.insert(id, event) {
            ensure!(previous == event, "conflicting update in batch");
        }
    }
    let mut tx = db.pool.begin().await?;
    // Lock the source before the archive so concurrent/replayed batches cannot regress it.
    let bound =
        sqlx::query(&db.sql("UPDATE bot_sources SET update_offset=update_offset WHERE tenant=?"))
            .bind(tenant)
            .execute(&mut *tx)
            .await?;
    ensure!(
        bound.rows_affected() == 1,
        "bot identity must be bound before polling"
    );
    let mut cursor: i64 =
        sqlx::query_scalar(&db.sql("SELECT update_offset FROM bot_sources WHERE tenant=?"))
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await?;
    let mut inserted = 0;
    for (id, event) in checked {
        let previous: Option<String> = sqlx::query_scalar(
            &db.sql("SELECT body FROM update_archive WHERE tenant=? AND update_id=?"),
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(previous) = previous {
            // Blanked since (a typed secret): the same update once blanked.
            let previous = serde_json::from_str::<Value>(&previous)?;
            ensure!(
                previous == *event || {
                    let mut blanked = event.clone();
                    redact(&mut blanked) && previous == blanked
                },
                "archived update conflicts with platform response"
            );
        } else {
            let accepted = access.is_some_and(|policy| policy.update(event));
            let decoded = serde_json::from_value::<crate::model::Update>(event.clone());
            let disposition = match (access, accepted, decoded.is_ok()) {
                (None, _, _) => "captured",
                (Some(_), false, _) => "quarantined",
                (_, true, false) => "unsupported",
                _ => "pending",
            };
            let body = serde_json::to_string(event)?;
            sqlx::query(&db.sql("INSERT INTO update_archive (tenant,update_id,body,disposition,received_at_ms) VALUES (?,?,?,?,?)"))
                .bind(tenant).bind(id).bind(&body).bind(disposition).bind(received_ms).execute(&mut *tx).await?;
            if disposition == "pending" {
                // Its chat's lane: an inbox page takes a few of each (10-01).
                let lane = decoded.as_ref().map(crate::runtime::lane_of).unwrap_or(0);
                sqlx::query(&db.sql("INSERT OR IGNORE INTO inbox (tenant,update_id,body,received_at,received_at_ms,lane) VALUES (?,?,?,?,?,?)"))
                    .bind(tenant).bind(id).bind(body).bind(received_ms / 1000).bind(received_ms).bind(lane).execute(&mut *tx).await?;
            }
            inserted += 1;
        }
        cursor = cursor.max(id + 1);
    }
    sqlx::query(&db.sql("UPDATE bot_sources SET update_offset=? WHERE tenant=?"))
        .bind(cursor)
        .bind(tenant)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(inserted)
}

#[derive(Serialize)]
pub struct ChatSummary {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub events: usize,
}
#[derive(Serialize)]
pub struct CaptureSummary {
    pub bot_id: i64,
    pub batches: usize,
    pub stored: usize,
    pub caught_up: bool,
    pub durable_next_offset: i64,
    pub groups: Vec<ChatSummary>,
}

pub async fn groups(db: &Database, tenant: &str) -> Result<Vec<ChatSummary>> {
    let rows =
        sqlx::query(&db.sql("SELECT body FROM update_archive WHERE tenant=? ORDER BY update_id"))
            .bind(tenant)
            .fetch_all(&db.pool)
            .await?;
    let mut chats: BTreeMap<i64, ChatSummary> = BTreeMap::new();
    for row in rows {
        let event: Value = serde_json::from_str(&row.try_get::<String, _>("body")?)?;
        for key in [
            "message",
            "edited_message",
            "channel_post",
            "edited_channel_post",
            "chat_join_request",
            "chat_member",
            "my_chat_member",
            "message_reaction",
            "callback_query",
        ] {
            let value = &event[key];
            let chat = if key == "callback_query" {
                &value["message"]["chat"]
            } else {
                &value["chat"]
            };
            let Some(id) = chat["id"].as_i64().filter(|id| *id < 0) else {
                continue;
            };
            let item = chats.entry(id).or_insert(ChatSummary {
                id,
                kind: String::new(),
                title: String::new(),
                events: 0,
            });
            item.kind = chat["type"].as_str().unwrap_or("").into();
            item.title = chat["title"].as_str().unwrap_or("").into();
            item.events += 1;
        }
    }
    Ok(chats.into_values().collect())
}

/// Bounded collection; no handlers, outgoing effects, negative offsets, or subscription changes.
pub async fn capture(
    db: &Database,
    api: &dyn BotApi,
    tenant: &str,
    max_batches: usize,
) -> Result<CaptureSummary> {
    ensure!(
        (1..=100).contains(&max_batches),
        "capture batches must be between 1 and 100"
    );
    let identity = api.call("getMe", json!({})).await?;
    let bot = identity["id"].as_i64().context("invalid bot identity")?;
    let webhook = api.call("getWebhookInfo", json!({})).await?;
    if !webhook["url"].as_str().is_some_and(str::is_empty) {
        bail!("webhook is active or unknown; capture refused");
    }
    bind_bot(db, tenant, bot).await?;
    let owner = uuid::Uuid::new_v4().to_string();
    let lease = format!("telegram:{bot}");
    ensure!(
        db.acquire_lease(&lease, &owner, now(), 90).await?,
        "another process holds this bot lease"
    );
    let result = async {
        let mut summary = CaptureSummary {
            bot_id: bot,
            batches: 0,
            stored: 0,
            caught_up: false,
            durable_next_offset: 0,
            groups: vec![],
        };
        for _ in 0..max_batches {
            ensure!(
                db.acquire_lease(&lease, &owner, now(), 90).await?,
                "bot lease lost"
            );
            let cursor = offset(db, tenant).await?;
            let batch = api
                .call(
                    "getUpdates",
                    json!({"offset":cursor,"limit":100,"timeout":0}),
                )
                .await?;
            let empty = batch.as_array().is_some_and(Vec::is_empty);
            summary.stored += capture_batch(db, tenant, &batch, now_millis()).await?;
            summary.batches += 1;
            if empty {
                summary.caught_up = true;
                break;
            }
        }
        summary.durable_next_offset = offset(db, tenant).await?;
        summary.groups = groups(db, tenant).await?;
        Ok(summary)
    }
    .await;
    // Do not release another owner's lease after an unexpected takeover.
    let released = sqlx::query(&db.sql("UPDATE leases SET expires_at=0 WHERE name=? AND owner=?"))
        .bind(lease)
        .bind(owner)
        .execute(&db.pool)
        .await;
    if result.is_ok() {
        released?;
    }
    result
}
