//! Telegram group upgrades. Physical message IDs are never reassigned to a new chat.
use crate::{
    bot::engine::Engine,
    content::{
        delivery::{self, AfterSend},
        group,
    },
    db::Database,
    model::{Effect, Scope, Update},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Any, Column, Row, Transaction};
use std::collections::BTreeSet;

const MOVED: &[&str] = &[
    "points",
    "verifications",
    "verification_decisions",
    "verification_releases",
    "lotteries",
    "orders",
    "grants",
    "entitlements",
    "member_visits",
    "reaction_tests",
    "reaction_chat_locks",
    "group_requests",
    "content_library",
    "member_actions",
    "point_adjustments",
    "card_titles",
    "card_group_assets",
    "moderators",
    "operators",
];

pub fn event(update: &Update) -> Result<Option<(i64, i64)>> {
    let Some(message) = &update.message else {
        return Ok(None);
    };
    let to = message.extra.get("migrate_to_chat_id");
    let from = message.extra.get("migrate_from_chat_id");
    let pair = match (to, from) {
        (None, None) => return Ok(None),
        (Some(to), None) if message.chat.kind == "group" => (
            message.chat.id,
            to.as_i64().context("invalid migration target")?,
        ),
        (None, Some(from)) if message.chat.kind == "supergroup" => (
            from.as_i64().context("invalid migration source")?,
            message.chat.id,
        ),
        _ => anyhow::bail!("invalid migration service event"),
    };
    ensure!(
        pair.0 < 0 && pair.1 < 0 && pair.0 != pair.1,
        "invalid migration pair"
    );
    Ok(Some(pair))
}

/// Basic groups upgrade once. Reject ambiguous chains rather than creating loops.
pub async fn resolve(db: &Database, tenant: &str, chat: i64) -> Result<i64> {
    let target: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT new_chat FROM chat_migrations WHERE tenant=? AND old_chat=? AND state='applied'",
    ))
    .bind(tenant)
    .bind(chat)
    .fetch_optional(&db.pool)
    .await?;
    Ok(target.unwrap_or(chat))
}
pub async fn identity(db: &Database, tenant: &str, chat: i64) -> Result<i64> {
    let original: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT old_chat FROM chat_migrations WHERE tenant=? AND new_chat=? AND state='applied'",
    ))
    .bind(tenant)
    .bind(chat)
    .fetch_optional(&db.pool)
    .await?;
    Ok(original.unwrap_or(chat))
}
pub async fn held_chats(db: &Database, tenant: &str) -> Result<BTreeSet<i64>> {
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        &db.sql("SELECT old_chat,new_chat,state FROM chat_migrations WHERE tenant=?"),
    )
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    let mut held = BTreeSet::new();
    for (old, new, state) in rows {
        held.insert(old);
        if state != "applied" {
            held.insert(new);
        }
    }
    Ok(held)
}
pub fn held_reference(held: &BTreeSet<i64>, body: &Value) -> bool {
    match body {
        Value::Array(items) => items.iter().any(|v| held_reference(held, v)),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            (matches!(
                key.as_str(),
                "chat" | "chat_id" | "from_chat_id" | "destination" | "report_chat" | "push_chat"
            ) && value.as_i64().is_some_and(|id| held.contains(&id)))
                || (matches!(key.as_str(), "required_chats" | "required_channels")
                    && value.as_array().is_some_and(|a| {
                        a.iter()
                            .any(|v| v.as_i64().is_some_and(|id| held.contains(&id)))
                    }))
                || held_reference(held, value)
        }),
        _ => false,
    }
}
pub async fn blocked(db: &Database, tenant: &str, chat: i64) -> Result<bool> {
    let count:i64=sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM chat_migrations WHERE tenant=? AND (old_chat=? OR (new_chat=? AND state<>'applied'))"))
        .bind(tenant).bind(chat).bind(chat).fetch_one(&db.pool).await?;
    Ok(count > 0)
}

pub async fn normalize_callback(db: &Database, tenant: &str, data: &str) -> Result<String> {
    let mut parts: Vec<String> = data.split(':').map(str::to_owned).collect();
    let index = match parts.first().map(String::as_str) {
        Some(
            "manage" | "bindui" | "ginfo" | "scancel" | "p" | "perm" | "gpcheck" | "m" | "f" | "s"
            | "preview" | "v" | "products" | "buy" | "rxnew" | "rxlist" | "members" | "member"
            | "memberfind" | "memberdo" | "membertime" | "memberhistory" | "pt" | "ptuser"
            | "ptselect" | "ptfind" | "ptedit" | "ptdelta" | "pthistory" | "ptrank" | "ptself"
            | "ptcheck" | "cardn" | "cardp" | "carda" | "cardu" | "pb" | "vr" | "aic" | "mlog"
            | "mods",
        ) => Some(1),
        Some("lib" | "new") => Some(2),
        _ => None,
    };
    if let Some(index) = index
        && let Some(value) = parts.get_mut(index)
        && let Ok(chat) = value.parse::<i64>()
    {
        *value = resolve(db, tenant, chat).await?.to_string();
    }
    Ok(parts.join(":"))
}
pub async fn retry(engine: &Engine, old: i64, at: i64) -> Result<(String, String)> {
    let (new, evidence): (i64, String) = sqlx::query_as(
        &engine
            .db
            .sql("SELECT new_chat,evidence FROM chat_migrations WHERE tenant=? AND old_chat=?"),
    )
    .bind(&engine.tenant)
    .bind(old)
    .fetch_optional(&engine.db.pool)
    .await?
    .context("no stored migration evidence")?;
    let update: Update = serde_json::from_str(&evidence)?;
    ensure!(
        event(&update)? == Some((old, new)),
        "stored migration evidence does not match"
    );
    ensure!(
        engine.access.chat(old) && engine.access.chat(new),
        "both migration IDs must be included in deployment scope"
    );
    engine.handle(&update, at).await?;
    Ok(sqlx::query_as(
        &engine
            .db
            .sql("SELECT state,reason FROM chat_migrations WHERE tenant=? AND old_chat=?"),
    )
    .bind(&engine.tenant)
    .bind(old)
    .fetch_one(&engine.db.pool)
    .await?)
}

/// A verification's message slot named after the old group: the group's
/// prompt (`verify:`) or the member's private question (`verify-dm:`).
fn verify_slot(slot: &str, old: i64, new: i64) -> Option<String> {
    ["verify", "verify-dm"].iter().find_map(|kind| {
        slot.strip_prefix(&format!("{kind}:{old}:"))
            .map(|tail| format!("{kind}:{new}:{tail}"))
    })
}
/// Only fields defined as chat references are transformed; numeric user IDs and text are not.
fn references(value: &mut Value, old: i64, new: i64) {
    match value {
        Value::Array(items) => {
            for item in items {
                references(item, old, new)
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                if matches!(
                    key.as_str(),
                    "chat"
                        | "chat_id"
                        | "from_chat_id"
                        | "destination"
                        | "report_chat"
                        | "push_chat"
                ) && item.as_i64() == Some(old)
                {
                    *item = json!(new);
                } else if matches!(key.as_str(), "required_chats" | "required_channels") {
                    if let Some(chats) = item.as_array_mut() {
                        for chat in chats {
                            if chat.as_i64() == Some(old) {
                                *chat = json!(new);
                            }
                        }
                    }
                } else if matches!(
                    key.as_str(),
                    "record_slot" | "delete_slot" | "unpin_slot" | "replace_slot"
                ) {
                    if let Some(moved) = item.as_str().and_then(|s| verify_slot(s, old, new)) {
                        *item = json!(moved);
                    }
                } else {
                    references(item, old, new)
                }
            }
        }
        _ => {}
    }
}
fn decoded_rows(rows: Vec<sqlx::any::AnyRow>) -> Result<Vec<Value>> {
    rows.into_iter()
        .map(|row| {
            let mut value = serde_json::Map::new();
            for column in row.columns() {
                let key = column.name();
                let cell = if let Ok(number) = row.try_get::<i64, _>(key) {
                    json!(number)
                } else {
                    json!(row.try_get::<String, _>(key)?)
                };
                value.insert(key.into(), cell);
            }
            Ok(Value::Object(value))
        })
        .collect()
}
async fn rows(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    tenant: &str,
    table: &str,
    chat: Option<i64>,
) -> Result<Vec<Value>> {
    let sql = db.sql(&format!(
        "SELECT * FROM {table} WHERE tenant=?{}",
        if chat.is_some() { " AND chat_id=?" } else { "" }
    ));
    let query = sqlx::query(&sql).bind(tenant);
    decoded_rows(if let Some(chat) = chat {
        query.bind(chat).fetch_all(&mut **tx).await?
    } else {
        query.fetch_all(&mut **tx).await?
    })
}
async fn snapshot(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    tenant: &str,
    old: i64,
    category: &str,
    body: &[Value],
) -> Result<()> {
    if body.is_empty() {
        return Ok(());
    }
    sqlx::query(&db.sql("INSERT OR IGNORE INTO chat_migration_snapshots (tenant,old_chat,category,body) VALUES (?,?,?,?)"))
        .bind(tenant).bind(old).bind(category).bind(serde_json::to_string(body)?).execute(&mut **tx).await?;
    Ok(())
}
async fn review(db: &Database, tenant: &str, old: i64, reason: &str) -> Result<Vec<Effect>> {
    sqlx::query(&db.sql("UPDATE chat_migrations SET state='review',reason=? WHERE tenant=? AND old_chat=? AND state<>'applied'"))
        .bind(reason).bind(tenant).bind(old).execute(&db.pool).await?;
    Ok(vec![])
}

/// The caller holds the engine write barrier through completion. No other handler,
/// scheduler, or network job can use a stale scope during this transaction.
pub async fn upgrade(
    engine: &Engine,
    update: &Update,
    old: i64,
    new: i64,
    at: i64,
) -> Result<Vec<Effect>> {
    let db = &engine.db;
    let tenant = &engine.tenant;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO chat_migrations (tenant,old_chat,new_chat,evidence,observed_at) VALUES (?,?,?,?,?)"))
        .bind(tenant).bind(old).bind(new).bind(serde_json::to_string(update)?).bind(at).execute(&db.pool).await?;
    let record: Option<(i64, String)> = sqlx::query_as(
        &db.sql("SELECT new_chat,state FROM chat_migrations WHERE tenant=? AND old_chat=?"),
    )
    .bind(tenant)
    .bind(old)
    .fetch_optional(&db.pool)
    .await?;
    let Some((existing, status)) = record else {
        anyhow::bail!("migration destination already belongs to a different source")
    };
    ensure!(
        existing == new,
        "migration target conflicts with existing evidence"
    );
    if status == "applied" {
        return Ok(vec![]);
    }
    if !engine.access.chat(old) || !engine.access.chat(new) {
        return review(
            db,
            tenant,
            old,
            "destination not included in deployment scope",
        )
        .await;
    }
    let chain: i64 =
        sqlx::query_scalar(&db.sql(
            "SELECT COUNT(*) FROM chat_migrations WHERE tenant=? AND (old_chat=? OR new_chat=?)",
        ))
        .bind(tenant)
        .bind(new)
        .bind(old)
        .fetch_one(&db.pool)
        .await?;
    if chain > 0 {
        return review(db, tenant, old, "migration chain requires review").await;
    }
    let info = engine.api.call("getChat", json!({"chat_id":new})).await?;
    if info["id"].as_i64() != Some(new) || info["type"] != "supergroup" {
        return review(
            db,
            tenant,
            old,
            "destination is not the expected supergroup",
        )
        .await;
    }
    let member = engine
        .api
        .call(
            "getChatMember",
            json!({"chat_id":new,"user_id":engine.bot_id}),
        )
        .await?;
    if member["status"] != "administrator" {
        return review(
            db,
            tenant,
            old,
            "bot is not an administrator in destination",
        )
        .await;
    }
    // Complete known successful local follow-ups before snapshotting old message slots.
    let delivered: Vec<String> = sqlx::query_scalar(
        &db.sql("SELECT id FROM jobs WHERE tenant=? AND chat_id=? AND state='delivered'"),
    )
    .bind(tenant)
    .bind(old)
    .fetch_all(&db.pool)
    .await?;
    for source in delivered {
        delivery::finish(db, tenant, &source, at).await?;
    }
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE chat_migrations SET reason=reason WHERE tenant=? AND old_chat=?"))
        .bind(tenant)
        .bind(old)
        .execute(&mut *tx)
        .await?;
    let state: String = sqlx::query_scalar(
        &db.sql("SELECT state FROM chat_migrations WHERE tenant=? AND old_chat=?"),
    )
    .bind(tenant)
    .bind(old)
    .fetch_one(&mut *tx)
    .await?;
    if state == "applied" {
        return Ok(vec![]);
    }
    // A destination with actual data is never silently overwritten or double-counted.
    for table in MOVED
        .iter()
        .copied()
        .chain(["point_entries", "message_history", "message_slots"])
    {
        let count: i64 = sqlx::query_scalar(&db.sql(&format!(
            "SELECT COUNT(*) FROM {table} WHERE tenant=? AND chat_id=?"
        )))
        .bind(tenant)
        .bind(new)
        .fetch_one(&mut *tx)
        .await?;
        if count > 0 {
            tx.rollback().await?;
            return review(
                db,
                tenant,
                old,
                &format!("destination contains existing {table}; merge review required"),
            )
            .await;
        }
    }
    let target_settings = rows(db, &mut tx, tenant, "settings", Some(new)).await?;
    for row in &target_settings {
        let value: Value =
            serde_json::from_str(row["body"].as_str().context("invalid settings row")?)?;
        let neutral = row["module"] == "group_state"
            && serde_json::from_value::<group::State>(value).is_ok_and(|s| {
                serde_json::to_value(s).ok() == serde_json::to_value(group::State::default()).ok()
            });
        if !neutral {
            tx.rollback().await?;
            return review(
                db,
                tenant,
                old,
                "destination has existing settings; merge review required",
            )
            .await;
        }
    }
    let jobs = rows(db, &mut tx, tenant, "jobs", None).await?;
    for job in &jobs {
        let original: Value = serde_json::from_str(job["body"].as_str().context("invalid job")?)?;
        let mut changed = original.clone();
        references(&mut changed, old, new);
        if (job["chat_id"] == old || job["chat_id"] == new || changed != original)
            && matches!(
                job["state"].as_str(),
                Some("running" | "delivered" | "uncertain")
            )
        {
            tx.rollback().await?;
            return review(
                db,
                tenant,
                old,
                "in-flight or uncertain platform work requires review",
            )
            .await;
        }
    }
    let source = Scope {
        tenant: tenant.clone(),
        chat: old,
    };
    let permissions: group::State = db.settings_tx(&mut tx, &source, "group_state").await?;
    if permissions.closed
        && group::normalized_permissions(&info["permissions"])? != permissions.applied
    {
        tx.rollback().await?;
        return review(
            db,
            tenant,
            old,
            "closed-group permissions differ at destination; preserve original baseline for review",
        )
        .await;
    }

    let source_settings = rows(db, &mut tx, tenant, "settings", Some(old)).await?;
    snapshot(db, &mut tx, tenant, old, "settings", &source_settings).await?;
    snapshot(
        db,
        &mut tx,
        tenant,
        old,
        "destination_settings",
        &target_settings,
    )
    .await?;
    for row in &source_settings {
        let module = row["module"].as_str().context("missing module")?;
        let mut body: Value =
            serde_json::from_str(row["body"].as_str().context("missing settings")?)?;
        references(&mut body, old, new);
        let body = serde_json::to_string(&body)?;
        sqlx::query(&db.sql("INSERT OR IGNORE INTO settings (tenant,chat_id,module,body,revision) VALUES (?,?,?,?,?)"))
            .bind(tenant).bind(new).bind(module).bind(&body).bind(row["revision"].as_i64().unwrap_or(1)+1).execute(&mut *tx).await?;
        sqlx::query(
            &db.sql("UPDATE settings SET body=? WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(body)
        .bind(tenant)
        .bind(new)
        .bind(module)
        .execute(&mut *tx)
        .await?;
    }
    for table in MOVED {
        let original = rows(db, &mut tx, tenant, table, Some(old)).await?;
        snapshot(db, &mut tx, tenant, old, table, &original).await?;
        sqlx::query(&db.sql(&format!(
            "UPDATE {table} SET chat_id=? WHERE tenant=? AND chat_id=?"
        )))
        .bind(new)
        .bind(tenant)
        .bind(old)
        .execute(&mut *tx)
        .await?;
    }
    // Existing message IDs belong to the old physical chat and remain there.
    // A pre-upgrade confirmation displayed a different scope; require a new proposal.
    sqlx::query(&db.sql("UPDATE member_actions SET state='cancelled' WHERE tenant=? AND chat_id=? AND state='pending'"))
        .bind(tenant).bind(new).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE point_adjustments SET state='cancelled' WHERE tenant=? AND chat_id=? AND state='pending'"))
        .bind(tenant).bind(new).execute(&mut *tx).await?;
    // Preserve answer evidence; end active timed tests whose question message moved.
    sqlx::query(&db.sql("UPDATE reaction_tests SET state='closed',message_id=0,revision=revision+1 WHERE tenant=? AND chat_id=? AND state='active'"))
        .bind(tenant).bind(new).execute(&mut *tx).await?;
    sqlx::query(
        &db.sql("UPDATE content_library SET revision=revision+1 WHERE tenant=? AND chat_id=?"),
    )
    .bind(tenant)
    .bind(new)
    .execute(&mut *tx)
    .await?;

    let entries = rows(db, &mut tx, tenant, "point_entries", Some(old)).await?;
    snapshot(db, &mut tx, tenant, old, "point_entries", &entries).await?;
    let prefix = format!("{tenant}:{old}:");
    for row in entries {
        let id = row["id"].as_str().context("missing ledger key")?;
        let suffix = id
            .strip_prefix(&prefix)
            .context("ledger key needs manual migration")?;
        let replacement = format!("{tenant}:{new}:{suffix}");
        ensure!(
            replacement.len() <= 160,
            "migrated ledger key exceeds supported length"
        );
        sqlx::query(&db.sql("UPDATE point_entries SET id=?,chat_id=? WHERE tenant=? AND id=?"))
            .bind(replacement)
            .bind(new)
            .bind(tenant)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    // References in other groups (required membership/reporting), orders, sessions and drafts.
    for (table, key) in [
        ("settings", "module"),
        ("lotteries", "id"),
        ("orders", "id"),
        ("verifications", "user_id"),
        ("sessions", "user_id"),
        ("content_library", "id"),
    ] {
        let original = rows(db, &mut tx, tenant, table, None).await?;
        let mut evidence = vec![];
        for row in original {
            if table == "settings" && row["chat_id"] == old {
                continue;
            }
            let mut body: Value =
                serde_json::from_str(row["body"].as_str().context("missing referenced body")?)?;
            let previous = body.clone();
            references(&mut body, old, new);
            // A group input prompt belongs to a physical message in the old chat.
            // Keep that reference as evidence and expire it instead of reusing its ID.
            let expire_prompt = table == "sessions" && previous["origin"]["chat"] == old;
            if expire_prompt {
                body["origin"] = previous["origin"].clone();
            }
            if body == previous {
                continue;
            }
            evidence.push(row.clone());
            let scoped = matches!(table, "settings" | "verifications");
            let revision = if matches!(table, "settings" | "content_library") {
                ",revision=revision+1"
            } else if expire_prompt {
                ",expires_at=0"
            } else {
                ""
            };
            let sql = db.sql(&format!(
                "UPDATE {table} SET body=?{revision} WHERE tenant=? AND {key}=?{}",
                if scoped { " AND chat_id=?" } else { "" }
            ));
            let query = sqlx::query(&sql)
                .bind(serde_json::to_string(&body)?)
                .bind(tenant);
            let query = if let Some(number) = row[key].as_i64() {
                query.bind(number)
            } else {
                query.bind(row[key].as_str().context("missing referenced key")?)
            };
            if scoped {
                query
                    .bind(row["chat_id"].as_i64().context("missing referenced chat")?)
                    .execute(&mut *tx)
                    .await?;
            } else {
                query.execute(&mut *tx).await?;
            }
        }
        snapshot(
            db,
            &mut tx,
            tenant,
            old,
            &format!("references_{table}"),
            &evidence,
        )
        .await?;
    }
    let mut job_evidence = vec![];
    for job in jobs {
        if job["state"] != "pending" {
            continue;
        }
        let original: Value =
            serde_json::from_str(job["body"].as_str().context("invalid job body")?)?;
        let mut body = original.clone();
        references(&mut body, old, new);
        if job["chat_id"] != old && body == original {
            continue;
        }
        job_evidence.push(job.clone());
        if let Some(id) = body["body"]["_content_revision"]["id"].as_str() {
            let revision: Option<i64> = sqlx::query_scalar(
                &db.sql("SELECT revision FROM content_library WHERE tenant=? AND id=?"),
            )
            .bind(tenant)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(revision) = revision {
                body["body"]["_content_revision"]["revision"] = json!(revision);
            }
        }
        let physical = &original["body"];
        let message_bound = job["kind"] == "telegram"
            && ((physical["chat_id"] == old
                && [
                    "message_id",
                    "message_ids",
                    "reply_parameters",
                    "reply_to_message_id",
                ]
                .iter()
                .any(|key| physical.get(*key).is_some()))
                || physical["from_chat_id"] == old);
        let (chat, body, state, reason) = if message_bound {
            (
                job["chat_id"].as_i64().context("missing job chat")?,
                original,
                "quarantined",
                "old physical message ID; migration review required",
            )
        } else {
            (
                if job["chat_id"] == old {
                    new
                } else {
                    job["chat_id"].as_i64().context("missing job chat")?
                },
                body,
                "pending",
                "",
            )
        };
        sqlx::query(&db.sql("UPDATE jobs SET chat_id=?,body=?,state=?,last_error=? WHERE tenant=? AND id=? AND state='pending'"))
            .bind(chat).bind(serde_json::to_string(&body)?).bind(state).bind(reason).bind(tenant).bind(job["id"].as_str().context("missing job id")?).execute(&mut *tx).await?;
    }
    snapshot(db, &mut tx, tenant, old, "pending_jobs", &job_evidence).await?;
    // Private verification messages retain their physical destination/message ID.
    let private_slots = rows(db, &mut tx, tenant, "message_slots", None).await?;
    let mut slot_evidence = vec![];
    for row in private_slots {
        let slot = row["slot"].as_str().context("missing slot")?;
        if row["chat_id"].as_i64().unwrap_or(0) <= 0 {
            continue;
        }
        if let Some(moved) = verify_slot(slot, old, new) {
            slot_evidence.push(row.clone());
            sqlx::query(
                &db.sql("UPDATE message_slots SET slot=? WHERE tenant=? AND chat_id=? AND slot=?"),
            )
            .bind(moved)
            .bind(tenant)
            .bind(row["chat_id"].as_i64().context("invalid slot chat")?)
            .bind(slot)
            .execute(&mut *tx)
            .await?;
        }
    }
    snapshot(db, &mut tx, tenant, old, "private_slots", &slot_evidence).await?;
    let old_chat = rows(db, &mut tx, tenant, "chats", Some(old)).await?;
    let new_chat = rows(db, &mut tx, tenant, "chats", Some(new)).await?;
    snapshot(db, &mut tx, tenant, old, "source_chat", &old_chat).await?;
    snapshot(db, &mut tx, tenant, old, "destination_chat", &new_chat).await?;
    let owner = old_chat
        .first()
        .and_then(|r| r["owner_id"].as_i64())
        .unwrap_or(0);
    sqlx::query(&db.sql("INSERT OR IGNORE INTO chats (tenant,chat_id,kind,title,owner_id) VALUES (?,?,'supergroup',?,?)"))
        .bind(tenant).bind(new).bind(info["title"].as_str().unwrap_or("")).bind(owner).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE chats SET active=0 WHERE tenant=? AND chat_id=?"))
        .bind(tenant)
        .bind(old)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        &db.sql("UPDATE chats SET active=1,kind='supergroup',title=? WHERE tenant=? AND chat_id=?"),
    )
    .bind(info["title"].as_str().unwrap_or(""))
    .bind(tenant)
    .bind(new)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("UPDATE chat_migrations SET state='applied',reason='',applied_at=? WHERE tenant=? AND old_chat=?"))
        .bind(at).bind(tenant).bind(old).execute(&mut *tx).await?;
    let mut notice = Effect::message(
        new,
        crate::bot::lang::choose(
            &crate::bot::lang::default_language(),
            "群組已升級，設定、積分與活動資料已銜接。原訊息的清理工作保留待查；進行中的反應測試已結束並保留紀錄。",
            "群组已升级，设置、积分与活动资料已衔接。原消息的清理工作保留待查；进行中的反应测试已结束并保留记录。",
            "The group was upgraded; settings, points and activity carried over. Cleanup of old messages is kept for review; a running reaction test ended and its record was kept.",
        ),
    );
    AfterSend {
        delete_after: 300,
        ..Default::default()
    }
    .attach(&mut notice)?;
    db.enqueue_effects_tx(
        &mut tx,
        &format!("{tenant}:migration:{old}:{new}"),
        tenant,
        &[notice],
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(vec![])
}
