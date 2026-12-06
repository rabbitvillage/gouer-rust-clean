//! 網頁後台「內容」區 (1.1 補五十五, 10-21; 使用者要參考機器人那種選群後的功能頁，網
//! 頁另寫原生表單): keyword replies, scheduled posts (with 批量工具: 批量建立,
//! 批次修改, 套用到其他群組), lotteries and a person's own materials on the
//! web page. The page is another face, not another logic: every change goes
//! through the functions the Telegram pages call (`library_apply`,
//! `library_set_field`, `post_batch_apply`, `archive_posts`, `copy_into`,
//! `set_post_batch`, `batch_posts`), the same checks, revisions, requests and
//! refusals, and what they put on record says it came from the web
//! (`library::SOURCE`). Each change also waits for a group's upgrade to
//! finish moving its data (`gate`), as an update does.
use super::{
    editor::LibraryAction,
    engine::Engine,
    groupcmds,
    postbatch::{self, BatchOutcome, Change, CopyResult, PostBatch},
    settings,
};
use crate::{
    content::{
        library::{self, Record},
        migration,
    },
    db::now,
    engagement::{lottery, stats},
    model::{Message, Scope, User},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::future::Future;

/// The kinds of record the web page lists: keyword replies, scheduled
/// posts, lotteries and materials.
pub const KINDS: [&str; 4] = ["kw", "ann", "lot", "mat"];

/// `work` as the web page's: what it puts on record says so.
async fn from_web<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    library::SOURCE.scope("web", work).await
}

impl Engine {
    /// Whether `actor` may see `chat`'s records of `kind` on the web page:
    /// the chat's management (from the cache, a view), or for materials
    /// their own (`chat` is their own id), as Telegram's list asks.
    pub(crate) async fn web_content_view(&self, chat: i64, kind: &str, actor: i64) -> Result<()> {
        ensure!(KINDS.contains(&kind), "未知種類。");
        self.require_scope(chat).await?;
        if kind == "mat" {
            ensure!(chat == actor, "這不是你的素材。");
            Ok(())
        } else {
            self.require_manage_view(chat, actor, now()).await
        }
    }
    /// `chat`'s records of `kind` that are not deleted, in the list's order
    /// (keyword replies and scheduled posts numbered oldest first, the
    /// others newest first); a person's materials for `chat` = them.
    pub(crate) async fn web_content_list(
        &self,
        chat: i64,
        kind: &str,
        actor: i64,
    ) -> Result<Vec<Record>> {
        self.web_content_view(chat, kind, actor).await?;
        if kind == "ann" {
            library::list_posts(&self.db, &self.scope(chat)).await
        } else {
            library::list_all(&self.db, &self.scope(chat), kind, actor).await
        }
    }
    /// Record `id` of `chat` for `actor`: opened as Telegram opens it (a
    /// view from the cache, `live` for a change; a channel's content also
    /// asks for the bot's right to post), and only as `chat`'s.
    pub(crate) async fn web_record(
        &self,
        chat: i64,
        id: &str,
        actor: i64,
        live: bool,
    ) -> Result<Record> {
        let record = library::get(&self.db, &self.tenant, id).await?;
        if record.scope.chat != chat || record.state == "archived" {
            bail!("項目不存在。");
        }
        self.editor_permission(&record, actor, !live).await?;
        Ok(record)
    }
    /// 新增 (新建抽獎 of type `lottery_type`) from the web page: a draft as
    /// Telegram's 新增 makes it, named by the click (`request`), so a
    /// repeated click finds the one it made.
    pub(crate) async fn web_content_create(
        &self,
        chat: i64,
        kind: &str,
        lottery_type: Option<&str>,
        actor: i64,
        request: &str,
        at: i64,
    ) -> Result<Record> {
        let _guard = self.gate.read().await;
        ensure!(KINDS.contains(&kind), "未知種類。");
        self.require_scope(chat).await?;
        if kind == "mat" {
            ensure!(chat == actor, "這不是你的素材。");
        } else {
            self.require_manage(chat, actor).await?;
        }
        let lottery_type = match (kind, lottery_type) {
            ("lot", Some(kind)) if super::editor::lottery_type_known(kind) => Some(kind),
            ("lot", _) => bail!("無效選項。"),
            _ => None,
        };
        from_web(async {
            let record =
                library::create_capped(&self.db, &self.scope(chat), kind, actor, request, at)
                    .await?;
            match lottery_type {
                Some(lottery_type) if record.body["kind"] != lottery_type => {
                    // As 新建抽獎 names a draft of the type it was made as.
                    let (language, _) = self.db.preferences(&self.tenant, actor).await?;
                    let mut body = record.body.clone();
                    body["kind"] = json!(lottery_type);
                    body["title"] = json!(super::editor::lottery_title(lottery_type, &language));
                    library::save(&self.db, &record, body, &record.state, actor, at).await
                }
                _ => Ok(record),
            }
        })
        .await
    }
    /// One field of record `id` set from the web page, as its value typed in
    /// Telegram (`message`, from the person): the record must still be at
    /// `revision`. The same field's input still awaited in Telegram is let
    /// go. The record as stored now.
    pub(crate) async fn web_content_field(
        &self,
        chat: i64,
        id: &str,
        revision: i64,
        key: &str,
        message: &Message,
        at: i64,
    ) -> Result<Record> {
        let _guard = self.gate.read().await;
        let actor = message.from.as_ref().context("缺少使用者。")?.id;
        let record = library::get(&self.db, &self.tenant, id).await?;
        ensure!(record.scope.chat == chat, "項目不存在。");
        let saved = from_web(self.library_set_field(id, revision, key, message, at)).await?;
        self.release_input(actor, id, at).await?;
        Ok(saved)
    }
    /// One click on record `id`'s page from the web page (`action`), with
    /// the revision the page showed; `request` names the click. Asked live,
    /// as Telegram asks a change. The record as stored now.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn web_content_action(
        &self,
        chat: i64,
        id: &str,
        revision: i64,
        action: &LibraryAction,
        actor: i64,
        request: &str,
        at: i64,
    ) -> Result<Record> {
        let _guard = self.gate.read().await;
        let record = self.web_record(chat, id, actor, true).await?;
        if record.revision != revision {
            bail!("內容已更新，請從列表重新開啟。");
        }
        // 開獎 and 取消 leave nothing on record in Telegram; the web page's
        // do, once: a click sent again finds the lottery already settled.
        let before = match action {
            LibraryAction::Draw | LibraryAction::Cancel if record.state == "published" => {
                Some(lottery::get(&self.db, &self.tenant, id).await?.2)
            }
            _ => None,
        };
        let saved = from_web(self.library_apply(&record, action, actor, request, at)).await?;
        let after = match before {
            Some(_) => Some(lottery::get(&self.db, &self.tenant, id).await?.2),
            None => None,
        };
        if let (Some(before), Some(state)) = (before, after)
            && state != before
        {
            self.db
                .audit(
                    &record.scope,
                    actor,
                    if matches!(action, LibraryAction::Draw) {
                        "lottery_drawn"
                    } else {
                        "lottery_cancelled"
                    },
                    &json!({"id": id, "state": state, "source": "web"}),
                )
                .await?;
        }
        self.release_input(actor, id, at).await?;
        Ok(saved)
    }
    /// 「傳到我的 Telegram」: record `id` as it would go out, into the
    /// person's private chat (Telegram's 預覽), queued under the click's
    /// own job (`{tenant}:web:preview:…`).
    pub(crate) async fn web_content_preview(
        &self,
        chat: i64,
        id: &str,
        person: &User,
        language: &str,
        request: &str,
        at: i64,
    ) -> Result<()> {
        let record = self.web_record(chat, id, person.id, true).await?;
        let effect = self.library_preview(&record, person, language)?;
        self.db
            .enqueue(
                &format!("{}:web:preview:{}:{request}", self.tenant, record.id),
                &Scope {
                    tenant: self.tenant.clone(),
                    chat: person.id,
                },
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await
    }
    /// The person's input awaited in Telegram for record `id` (its page was
    /// waiting for a typed value): let go once the web page has changed it.
    async fn release_input(&self, actor: i64, id: &str, at: i64) -> Result<()> {
        if let Some(session) = settings::session(&self.db, &self.tenant, actor, at).await?
            && session.module.starts_with(&format!("library/{id}/"))
        {
            settings::cancel(&self.db, &self.tenant, actor).await?;
        }
        Ok(())
    }

    /// A lottery's state for its page: draft, or (published) under way,
    /// drawing, drawn or cancelled, with its entries, or for 邀請／發言排名
    /// its standing so far (the first ten at most), and its winners once
    /// drawn, each with their name.
    pub(crate) async fn web_lottery_status(&self, record: &Record, at: i64) -> Result<Value> {
        if record.kind != "lot" || record.state != "published" {
            return Ok(json!({"state": "draft"}));
        }
        let (scope, published, state) = lottery::get(&self.db, &self.tenant, &record.id).await?;
        let ranked = published.kind.ranked();
        let entries: i64 = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"),
        )
        .bind(&record.id)
        .fetch_one(&self.db.pool)
        .await?;
        let standings = if ranked && state == "active" {
            let shown = published.winners.min(10) as i64;
            let rows = if published.kind == lottery::Kind::Talk {
                lottery::talk_standings(&self.db, &scope, &published, shown, at).await?
            } else {
                lottery::invite_standings(&self.db, &scope, &published, shown, at).await?
            };
            let ids: Vec<i64> = rows.iter().map(|(user, _)| *user).collect();
            let names = stats::names(&self.db, &self.tenant, &ids).await?;
            rows.iter()
                .zip(names)
                .map(|((user, count), name)| json!({"user": user, "name": name, "count": count}))
                .collect()
        } else {
            vec![]
        };
        let result: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT result FROM lotteries WHERE tenant=? AND id=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(&record.id)
        .bind(record.scope.chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let winners: Vec<i64> = result
            .as_deref()
            .and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or_default();
        let names = stats::names(&self.db, &self.tenant, &winners).await?;
        Ok(json!({
            "state": state,
            "ranked": ranked,
            "entries": entries,
            "closes_at": published.closes_at,
            "published_at": published.published_at,
            "standings": standings,
            "winners": winners
                .iter()
                .zip(names)
                .map(|(user, name)| json!({"user": user, "name": name}))
                .collect::<Vec<_>>(),
        }))
    }
    /// 抽獎's numbers (the Telegram page's 總覽): every lottery published in
    /// `chat`, drawn, under way (open or drawing) and cancelled.
    pub(crate) async fn web_lottery_counts(&self, chat: i64) -> Result<Value> {
        let rows: Vec<(String, i64)> = sqlx::query_as(&self.db.sql(
            "SELECT state,COUNT(*) FROM lotteries WHERE tenant=? AND chat_id=? GROUP BY state",
        ))
        .bind(&self.tenant)
        .bind(chat)
        .fetch_all(&self.db.pool)
        .await?;
        let count = |states: &[&str]| -> i64 {
            rows.iter()
                .filter(|(state, _)| states.contains(&state.as_str()))
                .map(|(_, n)| n)
                .sum()
        };
        Ok(json!({
            "total": rows.iter().map(|(_, n)| n).sum::<i64>(),
            "drawn": count(&["drawn"]),
            "active": count(&["active", "drawing"]),
            "cancelled": count(&["cancelled"]),
        }))
    }

    /// Whether `chat`'s 批量工具 is on (it is off until switched on).
    pub(crate) async fn post_batch_on(&self, chat: i64) -> Result<bool> {
        Ok(self
            .db
            .settings::<PostBatch>(&self.scope(chat), "postbatch")
            .await?
            .enabled)
    }
    async fn require_post_batch(&self, chat: i64) -> Result<()> {
        ensure!(self.post_batch_on(chat).await?, "批量工具尚未開啟。");
        Ok(())
    }
    /// 批量工具's switch from the web page (Telegram's `pb sw`).
    pub(crate) async fn web_post_batch_switch(
        &self,
        chat: i64,
        actor: i64,
        on: bool,
    ) -> Result<()> {
        let _guard = self.gate.read().await;
        from_web(self.set_post_batch(chat, actor, on)).await
    }
    /// 批量建立 from the web page: each of `messages` (the form's text, split
    /// at its lines of ---, and each file with its caption) becomes posts as
    /// a message sent to 批量建立 does, all switched off, all or none. The
    /// click (`request`) names them, so a repeated one creates nothing twice.
    pub(crate) async fn web_post_batch_create(
        &self,
        chat: i64,
        actor: i64,
        messages: &[Message],
        request: &str,
        at: i64,
    ) -> Result<Vec<String>> {
        let _guard = self.gate.read().await;
        self.post_permission(chat, actor, false).await?;
        self.require_post_batch(chat).await?;
        ensure!(!messages.is_empty(), "請傳送文字或媒體。");
        let mut items = vec![];
        for (index, message) in messages.iter().enumerate() {
            items.extend(postbatch::batch_posts(
                message,
                &format!("mk:{request}:{index}"),
                at,
            )?);
        }
        from_web(library::create_posts(
            &self.db,
            &self.scope(chat),
            actor,
            &items,
            at,
        ))
        .await
    }
    /// 批次修改 from the web page: `change` made to each of the posts `ids`.
    pub(crate) async fn web_post_batch_apply(
        &self,
        chat: i64,
        actor: i64,
        ids: &[String],
        change: Change,
        at: i64,
    ) -> Result<BatchOutcome> {
        let _guard = self.gate.read().await;
        self.require_post_batch(chat).await?;
        from_web(self.post_batch_apply(chat, actor, ids, change, at)).await
    }
    /// 刪除所選 from the web page: the posts `ids` deleted (archived).
    pub(crate) async fn web_post_batch_archive(
        &self,
        chat: i64,
        actor: i64,
        ids: &[String],
        at: i64,
    ) -> Result<(Vec<String>, Vec<(usize, anyhow::Error)>)> {
        let _guard = self.gate.read().await;
        self.post_permission(chat, actor, false).await?;
        self.require_post_batch(chat).await?;
        from_web(self.archive_posts(chat, actor, ids, at)).await
    }
    /// The chats `actor` may copy `chat`'s posts to (套用到其他群組's list,
    /// by name), each with its kind, and their tags with the chats in each.
    pub(crate) async fn web_copy_targets(
        &self,
        chat: i64,
        actor: i64,
        at: i64,
    ) -> Result<(Vec<Value>, Vec<Value>)> {
        self.post_permission(chat, actor, true).await?;
        let targets = self.copy_targets(chat, actor, at).await?;
        let kinds: Vec<(i64, String)> = sqlx::query_as(
            &self
                .db
                .sql("SELECT chat_id,kind FROM chats WHERE tenant=? AND active=1"),
        )
        .bind(&self.tenant)
        .fetch_all(&self.db.pool)
        .await?;
        let listed: Vec<Value> = targets
            .iter()
            .map(|(id, title)| {
                let kind = kinds
                    .iter()
                    .find(|(chat, _)| chat == id)
                    .map(|(_, kind)| kind.as_str())
                    .unwrap_or("supergroup");
                json!({"id": id, "title": title, "kind": kind})
            })
            .collect();
        let mut tags = vec![];
        for (tag, name, count) in groupcmds::tags(&self.db, &self.tenant, actor).await? {
            if count == 0 {
                continue;
            }
            let chats: Vec<i64> = sqlx::query_scalar(&self.db.sql(
                "SELECT chat_id FROM group_tag_chats WHERE tenant=? AND user_id=? AND tag_id=?",
            ))
            .bind(&self.tenant)
            .bind(actor)
            .bind(tag)
            .fetch_all(&self.db.pool)
            .await?;
            let chats: Vec<i64> = chats
                .into_iter()
                .filter(|c| targets.iter().any(|(id, _)| id == c))
                .collect();
            if !chats.is_empty() {
                tags.push(json!({"id": tag, "name": name, "chats": chats}));
            }
        }
        Ok((listed, tags))
    }
    /// 套用到其他群組 from the web page: the posts `ids` copied, switched off,
    /// into each of `targets` (rights asked live in every one); what each
    /// target got. The click (`request`) names the copies.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn web_copy_posts(
        &self,
        chat: i64,
        actor: i64,
        ids: &[String],
        targets: &[i64],
        request: &str,
        language: &str,
        at: i64,
    ) -> Result<Vec<CopyResult>> {
        let _guard = self.gate.read().await;
        self.post_permission(chat, actor, false).await?;
        self.require_post_batch(chat).await?;
        // Each chat once, by its id now, and never the chat copied from.
        let mut wanted = vec![];
        for target in targets {
            let target = migration::resolve(&self.db, &self.tenant, *target).await?;
            if target != chat && !wanted.contains(&target) {
                wanted.push(target);
            }
        }
        let posts = library::list_posts(&self.db, &self.scope(chat)).await?;
        let sources = postbatch::copy_check(ids, &wanted, &posts)?;
        from_web(self.copy_into(chat, actor, &sources, &wanted, request, language, at)).await
    }
}
