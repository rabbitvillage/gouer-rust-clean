use crate::model::{Effect, Scope, Update, User};
use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{Any, AnyPool, Row, Transaction, any::AnyPoolOptions};

pub mod contacts;

#[derive(Clone)]
pub struct Database {
    pub pool: AnyPool,
    pub postgres: bool,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub tenant: String,
    pub chat: i64,
    pub kind: String,
    pub body: Value,
    pub attempts: i64,
}

/// How long a claimed job is held before the runner takes it back (a
/// telegram send is then marked uncertain, other work runs again).
pub const JOB_LEASE_SECONDS: i64 = 120;
/// Updates of one chat on one inbox page (`pending_page`).
pub const LANE_PAGE: i64 = 10;

impl Database {
    pub async fn connect(url: &str) -> Result<Self> {
        sqlx::any::install_default_drivers();
        let postgres = url.starts_with("postgres:") || url.starts_with("postgresql:");
        let pool = AnyPoolOptions::new()
            .max_connections(if postgres { 5 } else { 1 })
            .acquire_timeout(std::time::Duration::from_secs(15))
            .connect(url)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "database connection failed; check private configuration and server"
                )
            })?;
        if !postgres {
            sqlx::query("PRAGMA journal_mode=WAL")
                .execute(&pool)
                .await?;
            sqlx::query("PRAGMA foreign_keys=ON").execute(&pool).await?;
            sqlx::query("PRAGMA busy_timeout=5000")
                .execute(&pool)
                .await?;
        }
        Ok(Self { pool, postgres })
    }
    pub async fn migrate(&self) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        if self.postgres {
            sqlx::query("SELECT pg_advisory_xact_lock(731405982)")
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("CREATE TABLE IF NOT EXISTS schema_versions (version BIGINT PRIMARY KEY, applied_at BIGINT NOT NULL)").execute(&mut *tx).await?;
        let versions: Vec<i64> = sqlx::query_scalar("SELECT version FROM schema_versions")
            .fetch_all(&mut *tx)
            .await?;
        for (version, source) in [
            (1i64, include_str!("../../migrations/0001_core.sql")),
            (
                2,
                include_str!("../../migrations/0002_job_dependencies.sql"),
            ),
            (3, include_str!("../../migrations/0003_content_library.sql")),
            (
                4,
                include_str!("../../migrations/0004_delivery_lifecycle.sql"),
            ),
            (5, include_str!("../../migrations/0005_reaction_tests.sql")),
            (6, include_str!("../../migrations/0006_group_requests.sql")),
            (7, include_str!("../../migrations/0007_update_archive.sql")),
            (8, include_str!("../../migrations/0008_chat_migrations.sql")),
            (
                9,
                include_str!("../../migrations/0009_verification_decisions.sql"),
            ),
            (10, include_str!("../../migrations/0010_member_actions.sql")),
            (
                11,
                include_str!("../../migrations/0011_point_adjustments.sql"),
            ),
            (12, include_str!("../../migrations/0012_warnings.sql")),
            (13, include_str!("../../migrations/0013_group_cards.sql")),
            (14, include_str!("../../migrations/0014_card_assets.sql")),
            (15, include_str!("../../migrations/0015_group_features.sql")),
            (16, include_str!("../../migrations/0016_invites_stats.sql")),
            (17, include_str!("../../migrations/0017_group_tags.sql")),
            (18, include_str!("../../migrations/0018_member_phones.sql")),
            (19, include_str!("../../migrations/0019_tier_styles.sql")),
            (20, include_str!("../../migrations/0020_ai_review.sql")),
            (
                21,
                include_str!("../../migrations/0021_moderation_fixes.sql"),
            ),
            (22, include_str!("../../migrations/0022_card_titles.sql")),
            (23, include_str!("../../migrations/0023_post_picks.sql")),
            (
                24,
                include_str!("../../migrations/0024_verification_modes.sql"),
            ),
            (25, include_str!("../../migrations/0025_ai_chat.sql")),
            (26, include_str!("../../migrations/0026_nsfw.sql")),
            (27, include_str!("../../migrations/0027_moderation_log.sql")),
            (28, include_str!("../../migrations/0028_group_ads.sql")),
            (29, include_str!("../../migrations/0029_operators.sql")),
            (30, include_str!("../../migrations/0030_ad_memory.sql")),
            (31, include_str!("../../migrations/0031_floodgate.sql")),
            (
                32,
                include_str!("../../migrations/0032_appeal_per_chat.sql"),
            ),
            (
                33,
                include_str!("../../migrations/0033_verification_releases.sql"),
            ),
            (
                34,
                include_str!("../../migrations/0034_emoji_reaction_counts.sql"),
            ),
            (
                35,
                include_str!("../../migrations/0035_bot_activations.sql"),
            ),
            (36, include_str!("../../migrations/0036_dashboard.sql")),
            (
                37,
                include_str!("../../migrations/0037_dashboard_shortcuts.sql"),
            ),
            (38, include_str!("../../migrations/0038_card_gallery.sql")),
            (
                39,
                include_str!("../../migrations/0039_message_history_digest_album.sql"),
            ),
            (
                40,
                include_str!("../../migrations/0040_private_contacts.sql"),
            ),
        ] {
            if versions.contains(&version) {
                continue;
            }
            for statement in source.split(';').filter(|v| !v.trim().is_empty()) {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .context("schema migration failed")?;
            }
            sqlx::query(&self.sql("INSERT INTO schema_versions (version,applied_at) VALUES (?,?)"))
                .bind(version)
                .bind(now())
                .execute(&mut *tx)
                .await?;
            // 私聊過的人 (1.1 補六十五): the new table is filled from the
            // raw archive in the same transaction, so it is never there
            // half-filled.
            if version == 40 {
                let added = self.backfill_contacts(&mut tx).await?;
                tracing::info!(added, "private contacts backfilled from the archive");
            }
        }
        tx.commit().await?;
        Ok(())
    }
    pub fn insert_ignore(&self) -> &'static str {
        "INSERT OR IGNORE"
    }
    pub fn sql(&self, sql: &str) -> String {
        if !self.postgres {
            return sql.to_owned();
        }
        let mut sql = sql.to_owned();
        if sql.starts_with("INSERT OR IGNORE ") {
            sql = sql.replacen("INSERT OR IGNORE ", "INSERT ", 1);
            sql.push_str(" ON CONFLICT DO NOTHING");
        }
        let mut out = String::with_capacity(sql.len() + 16);
        let mut parameter = 0;
        let mut quoted = false;
        for c in sql.chars() {
            if c == '\'' {
                quoted = !quoted;
            }
            if c == '?' && !quoted {
                parameter += 1;
                out.push('$');
                out.push_str(&parameter.to_string());
            } else {
                out.push(c);
            }
        }
        out
    }
    pub async fn health(&self) -> Result<()> {
        sqlx::query(&self.sql("SELECT 1"))
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn message_count(
        &self,
        scope: &Scope,
        user: i64,
        accepted: bool,
        window: Option<(i64, i64)>,
    ) -> Result<i64> {
        let sql=self.sql(&format!("SELECT COUNT(*) FROM message_history WHERE tenant=? AND (chat_id=? OR chat_id IN (SELECT old_chat FROM chat_migrations WHERE tenant=? AND new_chat=? AND state='applied')) AND user_id=?{}{}",if accepted{" AND accepted=1"}else{""},if window.is_some(){" AND sent_at>=? AND sent_at<=?"}else{""}));
        let query = sqlx::query_scalar(&sql)
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(user);
        Ok(if let Some((start, end)) = window {
            query.bind(start).bind(end).fetch_one(&self.pool).await?
        } else {
            query.fetch_one(&self.pool).await?
        })
    }
    /// The member's messages in this chat sent since `since`, oldest first,
    /// as `(message_id, sent_at, album)` (刷屏's waves, 09-30; the album,
    /// Telegram's `media_group_id`, since 1.1 補六十二, empty before).
    pub async fn recent_messages(
        &self,
        scope: &Scope,
        user: i64,
        since: i64,
    ) -> Result<Vec<(i64, i64, String)>> {
        Ok(sqlx::query_as(&self.sql(
            "SELECT message_id,sent_at,album FROM message_history WHERE tenant=? AND chat_id=? AND user_id=? AND sent_at>=? ORDER BY sent_at,message_id LIMIT 500",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(since)
        .fetch_all(&self.pool)
        .await?)
    }
    pub async fn settings<T: DeserializeOwned + Default>(
        &self,
        scope: &Scope,
        module: &str,
    ) -> Result<T> {
        Ok(self.settings_snapshot(scope, module).await?.0)
    }
    /// Read the policy and its revision together; queued work retains this exact revision.
    pub async fn settings_snapshot<T: DeserializeOwned + Default>(
        &self,
        scope: &Scope,
        module: &str,
    ) -> Result<(T, i64)> {
        let row: Option<(String, i64)> =
            sqlx::query_as(&self.sql(
                "SELECT body,revision FROM settings WHERE tenant=? AND chat_id=? AND module=?",
            ))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(module)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some((v, revision)) => Ok((
                serde_json::from_str(&v).context("stored settings are invalid")?,
                revision,
            )),
            None => Ok((T::default(), 0)),
        }
    }
    pub async fn put_settings<T: Serialize>(
        &self,
        scope: &Scope,
        module: &str,
        value: &T,
    ) -> Result<()> {
        let body = serde_json::to_string(value)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query(&self.sql(&format!(
            "{} INTO settings (tenant,chat_id,module,body) VALUES (?,?,?,?)",
            self.insert_ignore()
        )))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .bind(&body)
        .execute(&mut *tx)
        .await?;
        sqlx::query(&self.sql("UPDATE settings SET body=?,revision=revision+1 WHERE tenant=? AND chat_id=? AND module=?"))
            .bind(body).bind(&scope.tenant).bind(scope.chat).bind(module).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn settings_tx<T: DeserializeOwned + Default>(
        &self,
        tx: &mut Transaction<'_, Any>,
        scope: &Scope,
        module: &str,
    ) -> Result<T> {
        let body: Option<String> = sqlx::query_scalar(
            &self.sql("SELECT body FROM settings WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .fetch_optional(&mut **tx)
        .await?;
        body.map(|v| Ok(serde_json::from_str(&v)?))
            .unwrap_or_else(|| Ok(T::default()))
    }
    /// Serialize a read/modify/write against one module, including its initial insert.
    pub async fn edit_settings<F>(&self, scope: &Scope, module: &str, edit: F) -> Result<()>
    where
        F: FnOnce(Value) -> Result<Value> + Send,
    {
        let mut tx = self.pool.begin().await?;
        self.edit_settings_tx(&mut tx, scope, module, edit).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn edit_settings_tx<F>(
        &self,
        tx: &mut Transaction<'_, Any>,
        scope: &Scope,
        module: &str,
        edit: F,
    ) -> Result<()>
    where
        F: FnOnce(Value) -> Result<Value> + Send,
    {
        sqlx::query(&self.sql(
            "INSERT OR IGNORE INTO settings (tenant,chat_id,module,body) VALUES (?,?,?,'{}')",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .execute(&mut **tx)
        .await?;
        sqlx::query(&self.sql(
            "UPDATE settings SET revision=revision+1 WHERE tenant=? AND chat_id=? AND module=?",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .execute(&mut **tx)
        .await?;
        let body: String = sqlx::query_scalar(
            &self.sql("SELECT body FROM settings WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .fetch_one(&mut **tx)
        .await?;
        let body = edit(serde_json::from_str(&body)?)?;
        sqlx::query(
            &self.sql("UPDATE settings SET body=? WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(serde_json::to_string(&body)?)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(module)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
    pub async fn save_user(&self, tenant: &str, user: &User) -> Result<()> {
        let body = serde_json::to_string(user)?;
        // New users start on the deployment's default language and timezone;
        // stored preferences are never touched here.
        sqlx::query(&self.sql(&format!(
            "{} INTO users (tenant,user_id,body,language,timezone) VALUES (?,?,?,?,?)",
            self.insert_ignore()
        )))
        .bind(tenant)
        .bind(user.id)
        .bind(&body)
        .bind(crate::bot::lang::default_language())
        .bind(crate::bot::lang::default_timezone())
        .execute(&self.pool)
        .await?;
        sqlx::query(&self.sql("UPDATE users SET body=? WHERE tenant=? AND user_id=?"))
            .bind(body)
            .bind(tenant)
            .bind(user.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// A user as last seen (their stored record), if ever.
    pub async fn user(&self, tenant: &str, user: i64) -> Result<Option<User>> {
        let body: Option<String> =
            sqlx::query_scalar(&self.sql("SELECT body FROM users WHERE tenant=? AND user_id=?"))
                .bind(tenant)
                .bind(user)
                .fetch_optional(&self.pool)
                .await?;
        Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
    }
    pub async fn preferences(&self, tenant: &str, user: i64) -> Result<(String, String)> {
        Ok(sqlx::query_as(
            &self.sql("SELECT language,timezone FROM users WHERE tenant=? AND user_id=?"),
        )
        .bind(tenant)
        .bind(user)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or_else(|| {
            (
                crate::bot::lang::default_language(),
                crate::bot::lang::default_timezone(),
            )
        }))
    }
    pub async fn set_preferences(
        &self,
        tenant: &str,
        user: i64,
        language: &str,
        timezone: &str,
    ) -> Result<()> {
        if !matches!(language, "zh-TW" | "zh-CN" | "en") {
            bail!("unsupported language");
        }
        let _: chrono_tz::Tz = timezone.parse().context("unknown timezone")?;
        sqlx::query(
            &self.sql("UPDATE users SET language=?,timezone=? WHERE tenant=? AND user_id=?"),
        )
        .bind(language)
        .bind(timezone)
        .bind(tenant)
        .bind(user)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    /// The buyer of the clone that runs as `tenant`, when this bot is one: a
    /// clone runs as the tenant named by its `child_bots` id (09-30, ahead of
    /// A3 part 2, which creates and runs them).
    pub async fn clone_buyer(&self, tenant: &str) -> Result<Option<i64>> {
        Ok(
            sqlx::query_scalar(&self.sql("SELECT owner_id FROM child_bots WHERE id=?"))
                .bind(tenant)
                .fetch_optional(&self.pool)
                .await?,
        )
    }
    pub async fn receive(&self, tenant: &str, update: &Update) -> Result<bool> {
        self.receive_at_ms(tenant, update, now_millis()).await
    }
    pub async fn receive_at_ms(
        &self,
        tenant: &str,
        update: &Update,
        received_ms: i64,
    ) -> Result<bool> {
        let result = sqlx::query(&self.sql(&format!(
            "{} INTO inbox (tenant,update_id,body,received_at,received_at_ms,lane) VALUES (?,?,?,?,?,?)",
            self.insert_ignore()
        )))
        .bind(tenant)
        .bind(update.update_id)
        .bind(serde_json::to_string(update)?)
        .bind(received_ms / 1000)
        .bind(received_ms)
        .bind(crate::runtime::lane_of(update))
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
    pub async fn received_millis(&self, tenant: &str, update: i64, fallback: i64) -> Result<i64> {
        Ok(sqlx::query_scalar(
            &self.sql("SELECT received_at_ms FROM inbox WHERE tenant=? AND update_id=?"),
        )
        .bind(tenant)
        .bind(update)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(fallback))
    }
    /// Pending inbox rows with their receive time (ms), oldest first, at most
    /// 50, and at most `LANE_PAGE` of one chat's lane (10-01): a flood in one
    /// group leaves room on every page for the other chats. Whether more
    /// were pending than the page took.
    pub async fn pending_page(&self, tenant: &str) -> Result<(Vec<(i64, Update)>, bool)> {
        let rows: Vec<(i64, String, i64)> = sqlx::query_as(&self.sql(&format!(
            "SELECT i.received_at_ms, i.body, p.total FROM inbox i JOIN (SELECT update_id, total FROM (SELECT update_id, ROW_NUMBER() OVER (PARTITION BY lane ORDER BY update_id) AS n, COUNT(*) OVER () AS total FROM inbox WHERE tenant=? AND state='pending') ranked WHERE n<={LANE_PAGE} ORDER BY update_id LIMIT 50) p ON p.update_id=i.update_id WHERE i.tenant=? ORDER BY i.update_id"
        )))
        .bind(tenant)
        .bind(tenant)
        .fetch_all(&self.pool)
        .await?;
        let more = rows
            .first()
            .is_some_and(|(_, _, total)| *total > rows.len() as i64);
        let updates = rows
            .into_iter()
            .map(|(received_ms, v, _)| Ok((received_ms, serde_json::from_str(&v)?)))
            .collect::<Result<_>>()?;
        Ok((updates, more))
    }
    /// `pending_page`'s updates.
    pub async fn pending_updates(&self, tenant: &str) -> Result<Vec<(i64, Update)>> {
        Ok(self.pending_page(tenant).await?.0)
    }
    /// Pending inbox rows and the receive time (ms) of the oldest, for
    /// readiness (R73); uses the inbox_pending index.
    pub async fn inbox_backlog(&self, tenant: &str) -> Result<(i64, Option<i64>)> {
        Ok(sqlx::query_as(&self.sql(
            "SELECT COUNT(*), MIN(received_at_ms) FROM inbox WHERE tenant=? AND state='pending'",
        ))
        .bind(tenant)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn offset(&self, tenant: &str) -> Result<i64> {
        Ok(
            sqlx::query_scalar(&self.sql("SELECT update_offset FROM cursors WHERE tenant=?"))
                .bind(tenant)
                .fetch_optional(&self.pool)
                .await?
                .unwrap_or(0),
        )
    }
    pub async fn set_offset(&self, tenant: &str, value: i64) -> Result<()> {
        sqlx::query(&self.sql(&format!(
            "{} INTO cursors (tenant,update_offset) VALUES (?,?)",
            self.insert_ignore()
        )))
        .bind(tenant)
        .bind(value)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            &self.sql("UPDATE cursors SET update_offset=? WHERE tenant=? AND update_offset<?"),
        )
        .bind(value)
        .bind(tenant)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    pub async fn complete_update(
        &self,
        tenant: &str,
        update: i64,
        effects: &[Effect],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        self.enqueue_effects_tx(
            &mut tx,
            &format!("{tenant}:update:{update}"),
            tenant,
            effects,
            now(),
        )
        .await?;
        sqlx::query(&self.sql("UPDATE inbox SET state='done' WHERE tenant=? AND update_id=?"))
            .bind(tenant)
            .bind(update)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn enqueue(
        &self,
        id: &str,
        scope: &Scope,
        kind: &str,
        body: &Value,
        due_at: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        self.enqueue_tx(&mut tx, id, &scope.tenant, scope.chat, kind, body, due_at)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        id: &str,
        tenant: &str,
        chat: i64,
        kind: &str,
        body: &Value,
        due_at: i64,
    ) -> Result<()> {
        sqlx::query(&self.sql(&format!(
            "{} INTO jobs (id,tenant,chat_id,kind,body,due_at,priority) VALUES (?,?,?,?,?,?,?)",
            self.insert_ignore()
        )))
        .bind(id)
        .bind(tenant)
        .bind(chat)
        .bind(kind)
        .bind(serde_json::to_string(body)?)
        .bind(due_at)
        .bind(crate::floodgate::pacer::priority(kind, body))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
    /// Put `replacement` in the place of the failed job `failed`, in one
    /// transaction: the pending jobs that waited on `failed` wait on the
    /// replacement instead (so `claim_job` does not cancel them), the
    /// replacement is queued and `failed` is marked failed.
    #[allow(clippy::too_many_arguments)]
    pub async fn replace_failed_job(
        &self,
        tenant: &str,
        failed: &str,
        error: &str,
        replacement: &str,
        chat: i64,
        body: &Value,
        at: i64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(&self.sql(
            "UPDATE jobs SET depends_on=? WHERE tenant=? AND depends_on=? AND state='pending'",
        ))
        .bind(replacement)
        .bind(tenant)
        .bind(failed)
        .execute(&mut *tx)
        .await?;
        self.enqueue_tx(&mut tx, replacement, tenant, chat, "telegram", body, at)
            .await?;
        sqlx::query(
            &self.sql(
                "UPDATE jobs SET state='failed',last_error=?,due_at=?,lease_until=0 WHERE id=?",
            ),
        )
        .bind(error)
        .bind(at)
        .bind(failed)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn enqueue_effects_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        prefix: &str,
        tenant: &str,
        effects: &[Effect],
        at: i64,
    ) -> Result<()> {
        for (i, effect) in effects.iter().enumerate() {
            let id = format!("{prefix}:{i:04}");
            let parent = if i == 0 || effects[i - 1].method == "answerCallbackQuery" {
                String::new()
            } else {
                format!("{prefix}:{:04}", i - 1)
            };
            let chat = effect.body["chat_id"].as_i64().unwrap_or(0);
            self.enqueue_tx(
                tx,
                &id,
                tenant,
                chat,
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await?;
            sqlx::query(&self.sql("UPDATE jobs SET depends_on=? WHERE id=?"))
                .bind(parent)
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }
    /// Claim the jobs of one update that can run now (in order, parent done or
    /// none), for the private fast path; the job runner claims whatever is left.
    pub async fn claim_update_jobs(&self, tenant: &str, update: i64, at: i64) -> Result<Vec<Job>> {
        self.claim_prefixed_jobs(tenant, &format!("{tenant}:update:{update}:"), at)
            .await
    }
    /// Claim the ready jobs whose id starts with `prefix` (a fast path sends
    /// them from where they were created instead of waiting for the runner).
    pub async fn claim_prefixed_jobs(
        &self,
        tenant: &str,
        prefix: &str,
        at: i64,
    ) -> Result<Vec<Job>> {
        let held = crate::content::migration::held_chats(self, tenant).await?;
        let rows = sqlx::query(&self.sql("SELECT id,chat_id,kind,body,attempts FROM jobs WHERE tenant=? AND id LIKE ? AND state='pending' AND due_at<=? AND NOT EXISTS (SELECT 1 FROM jobs parent WHERE parent.id=jobs.depends_on AND parent.state<>'done') ORDER BY id"))
            .bind(tenant)
            .bind(format!("{prefix}%"))
            .bind(at)
            .fetch_all(&self.pool)
            .await?;
        let mut jobs = vec![];
        for row in rows {
            let chat: i64 = row.try_get("chat_id")?;
            let body: Value = serde_json::from_str(&row.try_get::<String, _>("body")?)?;
            if held.contains(&chat) || crate::content::migration::held_reference(&held, &body) {
                continue;
            }
            let id: String = row.try_get("id")?;
            let claimed = sqlx::query(&self.sql("UPDATE jobs SET state='running',lease_until=?,attempts=attempts+1 WHERE id=? AND tenant=? AND state='pending'"))
                .bind(at + JOB_LEASE_SECONDS)
                .bind(&id)
                .bind(tenant)
                .execute(&self.pool)
                .await?;
            if claimed.rows_affected() == 1 {
                jobs.push(Job {
                    id,
                    tenant: tenant.into(),
                    chat,
                    kind: row.try_get("kind")?,
                    body,
                    attempts: row.try_get::<i64, _>("attempts")? + 1,
                });
            }
        }
        Ok(jobs)
    }
    pub async fn claim_job(&self, tenant: &str, at: i64) -> Result<Option<Job>> {
        Ok(self.claim_jobs(tenant, at, 1).await?.pop())
    }
    /// Up to `limit` due jobs, claimed in order (priority, then due time):
    /// one round of the job runner. The housekeeping runs once for the round
    /// and the candidates are read once (10-01: claiming one at a time ran
    /// both for every job, and a flood's backlog outran the runner).
    pub async fn claim_jobs(&self, tenant: &str, at: i64, limit: usize) -> Result<Vec<Job>> {
        // A cancelled or terminally failed parent releases its dependents instead of
        // leaving them pending forever (e.g. the group notice behind a rejected private send).
        sqlx::query(&self.sql("UPDATE jobs SET state='cancelled',last_error='dependency cancelled' WHERE tenant=? AND state='pending' AND EXISTS (SELECT 1 FROM jobs parent WHERE parent.id=jobs.depends_on AND parent.state IN ('cancelled','failed'))"))
            .bind(tenant).execute(&self.pool).await?;
        // A leased network send has an uncertain outcome after a crash: never blind-resend it.
        sqlx::query(&self.sql("UPDATE jobs SET state='uncertain',last_error='delivery interrupted; operator review required' WHERE tenant=? AND kind='telegram' AND state='running' AND lease_until<?"))
            .bind(tenant).bind(at).execute(&self.pool).await?;
        // Other work runs again, up to five claims (R73): a job whose runs keep
        // taking the process down with them (stuck outside an await point)
        // would otherwise come back after every restart.
        sqlx::query(&self.sql("UPDATE jobs SET state='failed',last_error='unfinished after five runs; given up' WHERE tenant=? AND kind<>'telegram' AND state='running' AND lease_until<? AND attempts>=5"))
            .bind(tenant).bind(at).execute(&self.pool).await?;
        sqlx::query(&self.sql("UPDATE jobs SET state='pending' WHERE tenant=? AND kind<>'telegram' AND state='running' AND lease_until<?"))
            .bind(tenant).bind(at).execute(&self.pool).await?;
        let held = crate::content::migration::held_chats(self, tenant).await?;
        let mut cursor = (i64::MIN, i64::MIN, String::new());
        let mut claimed = vec![];
        while claimed.len() < limit {
            // Priority first (送出限速器 10-01): menus and moderation are
            // claimed ahead of a backlog of verification or welcome sends.
            let rows=sqlx::query(&self.sql("SELECT id,chat_id,kind,body,attempts,due_at,priority FROM jobs WHERE tenant=? AND state='pending' AND due_at<=? AND (priority>? OR (priority=? AND (due_at>? OR (due_at=? AND id>?)))) AND NOT EXISTS (SELECT 1 FROM jobs parent WHERE parent.id=jobs.depends_on AND parent.state<>'done') ORDER BY priority,due_at,id LIMIT 50"))
                .bind(tenant).bind(at).bind(cursor.0).bind(cursor.0).bind(cursor.1).bind(cursor.1).bind(&cursor.2).fetch_all(&self.pool).await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                cursor = (
                    row.try_get("priority")?,
                    row.try_get("due_at")?,
                    row.try_get("id")?,
                );
                let chat: i64 = row.try_get("chat_id")?;
                let body: Value = serde_json::from_str(&row.try_get::<String, _>("body")?)?;
                if held.contains(&chat) || crate::content::migration::held_reference(&held, &body) {
                    continue;
                }
                let id: String = row.try_get("id")?;
                let result=sqlx::query(&self.sql("UPDATE jobs SET state='running',lease_until=?,attempts=attempts+1 WHERE id=? AND tenant=? AND state='pending'"))
                    .bind(at+JOB_LEASE_SECONDS).bind(&id).bind(tenant).execute(&self.pool).await?;
                // Claimed elsewhere meanwhile (a fast path): the next one.
                if result.rows_affected() != 1 {
                    continue;
                }
                claimed.push(Job {
                    id,
                    tenant: tenant.into(),
                    chat,
                    kind: row.try_get("kind")?,
                    body,
                    attempts: row.try_get::<i64, _>("attempts")? + 1,
                });
                if claimed.len() == limit {
                    break;
                }
            }
        }
        Ok(claimed)
    }
    pub async fn finish_job(
        &self,
        id: &str,
        state: &str,
        error: &str,
        retry_at: i64,
    ) -> Result<()> {
        if !matches!(
            state,
            "done" | "pending" | "failed" | "uncertain" | "cancelled" | "quarantined"
        ) {
            bail!("invalid job state");
        }
        sqlx::query(
            &self.sql("UPDATE jobs SET state=?,last_error=?,due_at=?,lease_until=0 WHERE id=?"),
        )
        .bind(state)
        .bind(error)
        .bind(retry_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    /// A claimed job put back to wait until `due_at` without using up an
    /// attempt (送出限速器 10-01: it was never sent).
    pub async fn defer_job(&self, id: &str, due_at: i64) -> Result<()> {
        sqlx::query(&self.sql("UPDATE jobs SET state='pending',due_at=?,lease_until=0,attempts=CASE WHEN attempts>0 THEN attempts-1 ELSE 0 END,last_error='paced' WHERE id=? AND state='running'"))
            .bind(due_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn audit(&self, scope: &Scope, user: i64, action: &str, body: &Value) -> Result<()> {
        sqlx::query(&self.sql("INSERT INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
            .bind(uuid::Uuid::new_v4().to_string()).bind(&scope.tenant).bind(scope.chat).bind(user).bind(action).bind(serde_json::to_string(body)?).bind(now()).execute(&self.pool).await?;
        Ok(())
    }
    /// `audit` under the id `id`, unless a record goes by it already: whether
    /// this one was written. For what is to be noted, and so done, once,
    /// whoever else tries at the same moment.
    pub async fn audit_once(
        &self,
        id: &str,
        scope: &Scope,
        user: i64,
        action: &str,
        body: &Value,
    ) -> Result<bool> {
        let written = sqlx::query(&self.sql("INSERT OR IGNORE INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
            .bind(id).bind(&scope.tenant).bind(scope.chat).bind(user).bind(action).bind(serde_json::to_string(body)?).bind(now()).execute(&self.pool).await?;
        Ok(written.rows_affected() > 0)
    }
    /// `audit` within `tx`: on record only if the change it records is.
    pub async fn audit_tx(
        &self,
        tx: &mut Transaction<'_, Any>,
        scope: &Scope,
        user: i64,
        action: &str,
        body: &Value,
    ) -> Result<()> {
        sqlx::query(&self.sql("INSERT INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
            .bind(uuid::Uuid::new_v4().to_string()).bind(&scope.tenant).bind(scope.chat).bind(user).bind(action).bind(serde_json::to_string(body)?).bind(now()).execute(&mut **tx).await?;
        Ok(())
    }
    pub async fn acquire_lease(
        &self,
        name: &str,
        owner: &str,
        at: i64,
        seconds: i64,
    ) -> Result<bool> {
        sqlx::query(&self.sql(&format!(
            "{} INTO leases (name,owner,expires_at) VALUES (?,?,?)",
            self.insert_ignore()
        )))
        .bind(name)
        .bind(owner)
        .bind(at + seconds)
        .execute(&self.pool)
        .await?;
        sqlx::query(&self.sql(
            "UPDATE leases SET owner=?,expires_at=? WHERE name=? AND (owner=? OR expires_at<?)",
        ))
        .bind(owner)
        .bind(at + seconds)
        .bind(name)
        .bind(owner)
        .bind(at)
        .execute(&self.pool)
        .await?;
        let held: String = sqlx::query_scalar(&self.sql("SELECT owner FROM leases WHERE name=?"))
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(held == owner)
    }
    /// Give the lease up at once (a stopping service), so the next process
    /// need not wait for it to expire; only the owner's own lease.
    pub async fn release_lease(&self, name: &str, owner: &str) -> Result<()> {
        sqlx::query(&self.sql("UPDATE leases SET expires_at=0 WHERE name=? AND owner=?"))
            .bind(name)
            .bind(owner)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
