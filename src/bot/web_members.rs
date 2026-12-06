//! 網頁後台「成員與紀錄」(1.1 補五十五, F 成員): what the member pages of
//! the web dashboard ask of the bot. The page is another face, not another
//! logic: the member list is the member panel's (`member_actions::seen`),
//! a member's card is its (`member_actions::card`), an action is proposed
//! and confirmed as there (`member_actions::propose`, `confirm_from`, the
//! same checks, the same queued jobs), only marked as the web's so the
//! moderation log says where it came from. The records (處置紀錄), the
//! warnings (警告紀錄) and who the records say is banned are read from
//! what the bot keeps.
use super::{
    engine::Engine,
    members::duration,
    modlog::{known_name, member_of},
    ui,
};
use crate::{
    db::now,
    engagement::points,
    moderation::{
        member_actions::{self as actions, Action},
        modlog::{self, Filter, Record},
        rules::WarnSettings,
        warnings,
    },
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Rows on one page of the member pages.
pub const PAGE_SIZE: i64 = 20;
/// Records a member's card shows.
pub const CARD_RECORDS: i64 = 5;
/// The longest search the member list takes.
pub const SEARCH_MAX: usize = 64;
/// A job's states that will not change any more.
const SETTLED: [&str; 5] = ["done", "failed", "cancelled", "quarantined", "uncertain"];

/// The member panel's words for `key` (`member.<key>`), without the emoji
/// Telegram's buttons start with (the page draws its own icons).
fn words(language: &str, key: &str) -> String {
    plain(&ui::text(language, &format!("member.{key}")))
}
fn plain(text: &str) -> String {
    text.trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim()
        .to_owned()
}

impl Engine {
    /// The member list (成員): the people the bot has seen in the group, the
    /// latest first, a page of [`PAGE_SIZE`], with what is known of each
    /// without asking Telegram (their status when the panel's lookup has
    /// it, their warnings that count); with `search`, only those whose name,
    /// @username or id holds it, and the one person it names exactly (a
    /// number, or an @username the bot has seen) to open directly. A view.
    pub async fn web_members(
        &self,
        chat: i64,
        actor: i64,
        search: &str,
        page: i64,
        language: &str,
    ) -> Result<Value> {
        let at = now();
        let (manage, info) = tokio::join!(
            self.require_manage_as(chat, actor, false),
            self.chat_as(chat, false)
        );
        manage?;
        let info = info?;
        ensure!(
            matches!(info["type"].as_str(), Some("group" | "supergroup")),
            "成員管理只適用於群組。"
        );
        ensure!((0..=1000).contains(&page), "頁碼無效。");
        let scope = self.scope(chat);
        let search: String = search.trim().chars().take(SEARCH_MAX).collect();
        let people_here = (actor, self.bot_id);
        let (people, total) = if search.is_empty() {
            let people = actions::seen(
                &self.db,
                &scope,
                people_here,
                page * PAGE_SIZE,
                PAGE_SIZE,
                None,
            )
            .await?;
            let total = actions::seen_count(&self.db, &scope, people_here).await?;
            (people, total)
        } else {
            // A search looks through the latest candidates once.
            let found = actions::seen(
                &self.db,
                &scope,
                people_here,
                0,
                actions::SEARCHED,
                Some(search.as_str()),
            )
            .await?;
            let total = found.len() as i64;
            let shown = found
                .into_iter()
                .skip((page * PAGE_SIZE) as usize)
                .take(PAGE_SIZE as usize)
                .collect();
            (shown, total)
        };
        let ids: Vec<i64> = people.iter().map(|p| p.id).collect();
        let counts = warnings::counts(self, &scope, &ids, at).await?;
        let warn: WarnSettings = self.db.settings(&scope, "warn").await?;
        let rows: Vec<Value> = people
            .iter()
            .map(|person| {
                let status = self
                    .lookups
                    .member(chat, person.id, at)
                    .and_then(|m| m["status"].as_str().map(str::to_owned));
                json!({
                    "id": person.id,
                    "name": person.name,
                    "username": person.username,
                    "latest": person.latest,
                    "status": status,
                    "status_label": status.as_deref().map(|s| ui::member_status(language, s)),
                    "warnings": counts.get(&person.id).copied().unwrap_or(0),
                })
            })
            .collect();
        let exact = match self.member_named(&search).await? {
            Some(id) if id != self.bot_id => Some(json!({
                "id": id,
                "name": known_name(self, id).await?,
                "self": id == actor,
            })),
            _ => None,
        };
        Ok(json!({
            "rows": rows,
            "page": page,
            "size": PAGE_SIZE,
            "total": total,
            "search": search,
            "exact": exact,
            "limit": warn.limit,
            "supergroup": info["type"] == "supergroup",
            "hint": ui::text(language, "member.recent_hint"),
        }))
    }
    /// The member `text` names exactly: a positive number (anyone, as the
    /// panel's 查找成員 takes), or an @username of someone the bot has seen.
    pub async fn member_named(&self, text: &str) -> Result<Option<i64>> {
        let text = text.trim();
        // An @username as Telegram allows one (letters, digits and `_`, 32
        // at most); anything else is part of a name, not an @username.
        if let Some(name) = text.strip_prefix('@')
            && (name.is_empty()
                || name.len() > 32
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Ok(None);
        }
        member_of(self, text).await
    }
    /// One member's card (成員詳情): the member panel's view (who, their
    /// status, the actions that apply, all from the short-lived cache), their
    /// warnings that count and the limit, their points, and the latest
    /// records by or on them.
    pub async fn web_member(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        language: &str,
    ) -> Result<Value> {
        let at = now();
        let card = actions::card(self, chat, actor, target).await?;
        let scope = self.scope(chat);
        let warn: WarnSettings = self.db.settings(&scope, "warn").await?;
        let warned = warnings::count_at(self, &scope, target, at).await?;
        let ledger: points::Settings = self.db.settings(&scope, "points").await?;
        let balance = points::balance(&self.db, &scope, target).await?;
        let filter = Filter {
            member: Some(target),
            ..Filter::default()
        };
        let (records, total) =
            modlog::page_filtered(&self.db, &scope, &filter, 0, CARD_RECORDS, at).await?;
        let timed: Vec<&str> = card
            .actions
            .iter()
            .copied()
            .filter(|kind| actions::timed(kind, card.supergroup))
            .collect();
        Ok(json!({
            "id": target,
            "name": card.name,
            "username": card.username,
            "status": card.status,
            "status_label": ui::member_status(language, &card.status),
            "supergroup": card.supergroup,
            "actions": card.actions,
            "timed": timed,
            "self": target == actor,
            "notice": if card.actions.is_empty() {
                ui::text(language, "member.protected")
            } else {
                ui::text(language, "member.action_hint")
            },
            "warnings": {
                "count": warned,
                "limit": warn.limit,
                "expire_days": warn.expire_days,
            },
            "points": {"enabled": ledger.enabled, "balance": balance},
            "records": self.web_records(&records).await?,
            "records_total": total,
        }))
    }
    /// A member action chosen on the page: recorded for the person to
    /// confirm, as the member panel records one (the same checks, from the
    /// short-lived cache; nothing is queued yet). `request` is the click's
    /// own (`web:<uuid>`): sent again, it is the same record.
    #[allow(clippy::too_many_arguments)]
    pub async fn web_member_propose(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        kind: &str,
        seconds: i64,
        request: &str,
        at: i64,
    ) -> Result<Action> {
        // Not while a group's upgrade moves its data (as an update would).
        let _guard = self.gate.read().await;
        ensure!(actions::KINDS.contains(&kind), "成員操作或時間無效。");
        actions::propose(self, chat, actor, target, kind, seconds, request, at).await
    }
    /// The person's member action in `chat`, confirmed (the same live
    /// checks, its jobs queued with the confirmation, on the moderation log
    /// as the web's) or cancelled; as the member panel's 確認執行 and
    /// 取消這次操作 do. Only by who proposed it.
    pub async fn web_member_decide(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        cancel: bool,
        at: i64,
    ) -> Result<Action> {
        let _guard = self.gate.read().await;
        let item = self.web_member_action(chat, actor, id).await?;
        actions::confirm_from(self, &item.id, actor, cancel, at, "web").await
    }
    /// The person's member action in `chat`, as stored: theirs only, and
    /// only for whoever may still open the group's pages.
    pub async fn web_member_action(&self, chat: i64, actor: i64, id: &str) -> Result<Action> {
        ensure!(
            !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
            "找不到成員操作紀錄。"
        );
        let item = actions::get(&self.db, &self.tenant, id).await?;
        ensure!(item.scope.chat == chat, "找不到成員操作紀錄。");
        ensure!(item.actor == actor, "請由發起確認的管理員操作。");
        self.require_manage_as(chat, actor, false).await?;
        Ok(item)
    }
    /// A member action as the page shows it: what, to whom, its state, and
    /// once confirmed each of its jobs' (a kick has two: the removal and
    /// the release), in the member panel's words.
    pub async fn web_action_json(&self, item: &Action, language: &str, at: i64) -> Result<Value> {
        let state = if item.state == "pending" && item.expires <= at {
            "expired"
        } else {
            item.state.as_str()
        };
        let mut jobs = vec![];
        if state == "confirmed" {
            for (i, (job, result)) in actions::jobs(&self.db, item).await?.iter().enumerate() {
                let valid = serde_json::from_str::<Value>(result)
                    .ok()
                    .is_some_and(|v| v["response"] == true);
                let job = if job == "done" && !valid {
                    "uncertain"
                } else {
                    job.as_str()
                };
                let step = if item.kind == "kick" && i == 1 {
                    "kick_release"
                } else {
                    item.kind.as_str()
                };
                jobs.push(json!({
                    "step": step,
                    "step_label": words(language, step),
                    "state": job,
                    "label": words(language, &format!("job.{job}")),
                }));
            }
        }
        let uncertain = jobs.iter().any(|j| j["state"] == "uncertain");
        let settled = state != "confirmed"
            || (!jobs.is_empty()
                && jobs
                    .iter()
                    .all(|j| j["state"].as_str().is_some_and(|s| SETTLED.contains(&s))));
        let hint = match item.kind.as_str() {
            "kick" => words(language, "kick_hint"),
            "unmute" => words(language, "unmute_hint"),
            "ban" if item.seconds == 0 => words(language, "ban_hint"),
            _ => String::new(),
        };
        Ok(json!({
            "id": item.id,
            "chat": item.scope.chat,
            "chat_label": item.chat_label,
            "target": item.target,
            "target_label": item.target_label,
            "kind": item.kind,
            "kind_label": words(language, &item.kind),
            "seconds": item.seconds,
            "duration_label": duration(language, &item.kind, item.seconds),
            "state": state,
            "state_label": if state == "confirmed" {
                words(language, "queued")
            } else {
                words(language, &format!("state.{state}"))
            },
            "created_at": item.created_at,
            "expires_at": item.expires,
            "confirmed_at": item.confirmed_at,
            "jobs": jobs,
            "uncertain": uncertain,
            "uncertain_hint": if uncertain { words(language, "uncertain_hint") } else { String::new() },
            "settled": settled,
            "hint": hint,
        }))
    }
    /// 我的操作紀錄: the person's member actions in the group, the newest
    /// first, eight to a page (as the member panel's).
    pub async fn web_member_history(
        &self,
        chat: i64,
        actor: i64,
        page: usize,
        language: &str,
    ) -> Result<Value> {
        self.require_manage_as(chat, actor, false).await?;
        let at = now();
        let scope = self.scope(chat);
        let items = actions::history(&self.db, &scope, actor, page).await?;
        let total = actions::history_count(&self.db, &scope, actor).await?;
        let mut rows = vec![];
        for item in items.iter().take(8) {
            rows.push(self.web_action_json(item, language, at).await?);
        }
        Ok(json!({"rows": rows, "page": page, "size": 8, "total": total}))
    }
    /// Records as the page lists them: when, what (and for how long), on
    /// whom, by whom or, acting alone, by which rule, and from where.
    pub async fn web_records(&self, records: &[Record]) -> Result<Vec<Value>> {
        let mut names: HashMap<i64, String> = HashMap::new();
        let mut rows = vec![];
        for record in records {
            let entry = &record.entry;
            for user in [entry.actor, entry.target] {
                if user != 0 && !names.contains_key(&user) {
                    let name = known_name(self, user).await?;
                    names.insert(user, name);
                }
            }
            // The rule or review that acted alone (and the self-service
            // unmute, the member's own).
            let automatic = entry.actor == 0 || entry.source == "appeal";
            rows.push(json!({
                "at": record.at,
                "action": entry.action,
                "seconds": entry.seconds,
                "source": entry.source,
                "automatic": automatic,
                "actor": (!automatic).then(|| json!({"id": entry.actor, "name": names.get(&entry.actor)})),
                "target": {"id": entry.target, "name": names.get(&entry.target)},
            }));
        }
        Ok(rows)
    }
    /// 處置紀錄 narrowed by `filter`, a page of `size` (past the last page:
    /// the last page left, as the panel does), with the member it is
    /// narrowed to by name. A view.
    pub async fn web_modlog(
        &self,
        chat: i64,
        actor: i64,
        filter: &Filter,
        page: i64,
        size: i64,
    ) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        ensure!((0..=10_000).contains(&page), "頁碼無效。");
        let scope = self.scope(chat);
        let (mut records, total) =
            modlog::page_filtered(&self.db, &scope, filter, page, size, at).await?;
        let mut page = page;
        if records.is_empty() && page > 0 && total > 0 {
            page = (total - 1) / size;
            records = modlog::page_filtered(&self.db, &scope, filter, page, size, at)
                .await?
                .0;
        }
        let member = match filter.member {
            Some(id) => Some(json!({"id": id, "name": known_name(self, id).await?})),
            None => None,
        };
        Ok(json!({
            "rows": self.web_records(&records).await?,
            "total": total,
            "page": page,
            "size": size,
            "member": member,
            "keep_days": modlog::KEEP_SECONDS / 86400,
        }))
    }
    /// 警告紀錄: the members with warnings that count now, the latest warned
    /// first, with the group's limit and how long one counts. A view.
    pub async fn web_warnings(&self, chat: i64, actor: i64, page: i64) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let scope = self.scope(chat);
        let warn: WarnSettings = self.db.settings(&scope, "warn").await?;
        let (warned, total) = warnings::members_warned(self, &scope, at, page, PAGE_SIZE).await?;
        let mut rows = vec![];
        for item in &warned {
            rows.push(json!({
                "user": {"id": item.user, "name": known_name(self, item.user).await?},
                "count": item.count,
                "latest": item.latest,
            }));
        }
        Ok(json!({
            "rows": rows,
            "total": total,
            "page": page,
            "size": PAGE_SIZE,
            "limit": warn.limit,
            "expire_days": warn.expire_days,
            "enabled": warn.enabled,
        }))
    }
    /// One member's warnings on record, newest first, each saying whether
    /// it counts now and who gave it (or which rule). A view.
    pub async fn web_member_warnings(&self, chat: i64, actor: i64, user: i64) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        ensure!(user > 0, "請輸入有效的使用者識別碼。");
        let scope = self.scope(chat);
        let warn: WarnSettings = self.db.settings(&scope, "warn").await?;
        let (list, _) = warnings::list(self, &scope, user, at).await?;
        let mut names: HashMap<i64, String> = HashMap::new();
        let mut events = vec![];
        for item in &list {
            if item.actor != 0 && !names.contains_key(&item.actor) {
                let name = known_name(self, item.actor).await?;
                names.insert(item.actor, name);
            }
            events.push(json!({
                "at": item.at,
                "source": item.source,
                "weight": item.weight,
                "counts": item.counts,
                "actor": (item.actor != 0).then(|| json!({"id": item.actor, "name": names.get(&item.actor)})),
            }));
        }
        let count: i64 = list.iter().filter(|w| w.counts).map(|w| w.weight).sum();
        Ok(json!({
            "user": {"id": user, "name": known_name(self, user).await?},
            "count": count,
            "limit": warn.limit,
            "expire_days": warn.expire_days,
            "events": events,
        }))
    }
    /// 撤銷一次 from the page: the newest warning of `user` that counts
    /// taken back, as 撤销警告 takes it (on the moderation log, as the
    /// web's, under the click's `request`, so a retried request takes back
    /// one only); no notice in the group, as the member menu's actions
    /// make none. Whoever may operate the bot here, asked live. The count
    /// left (`revoked` false: none counted).
    pub async fn web_revoke_warning(
        &self,
        chat: i64,
        actor: i64,
        user: i64,
        request: &str,
        at: i64,
    ) -> Result<Value> {
        let _guard = self.gate.read().await;
        ensure!(user > 0, "請輸入有效的使用者識別碼。");
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let warn: WarnSettings = self.db.settings(&scope, "warn").await?;
        let left = warnings::revoke_by(self, &scope, user, request, actor, "web", at).await?;
        if let Some(count) = left {
            self.db
                .audit(
                    &scope,
                    actor,
                    "warning_revoked",
                    &json!({"target":user,"count":count,"limit":warn.limit,"request":request,"source":"web"}),
                )
                .await?;
        }
        Ok(json!({
            "revoked": left.is_some(),
            "count": left.unwrap_or(0),
            "limit": warn.limit,
        }))
    }
    /// 封禁中: who the records say is banned here now (a guess; see
    /// `modlog::banned`), a page of [`PAGE_SIZE`]. A view.
    pub async fn web_banned(&self, chat: i64, actor: i64, page: i64) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        ensure!((0..=10_000).contains(&page), "頁碼無效。");
        let banned = modlog::banned(&self.db, &self.scope(chat), at).await?;
        let total = banned.len() as i64;
        let shown: Vec<Record> = banned
            .into_iter()
            .skip((page * PAGE_SIZE) as usize)
            .take(PAGE_SIZE as usize)
            .collect();
        Ok(json!({
            "rows": self.web_records(&shown).await?,
            "total": total,
            "page": page,
            "size": PAGE_SIZE,
        }))
    }
    /// 黑名單: whether the group turns away those on the shared blacklist
    /// (入群驗證's 拒絕共享黑名單入群), and the entries that came from this
    /// group (a reaction test's 加入共享黑名單) or from this deployment, the
    /// newest first; with how many the shared list holds in all. Read only:
    /// the shared list is every deployment's, so none is taken off here. A
    /// view.
    pub async fn web_blacklist(&self, chat: i64, actor: i64, page: i64) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        ensure!((0..=10_000).contains(&page), "頁碼無效。");
        let scope = self.scope(chat);
        let verification: Value = crate::bot::settings::current(&self.db, &scope, "verification")
            .await
            .unwrap_or(Value::Null);
        let rows: Vec<(i64, String, i64, i64, String)> = sqlx::query_as(&self.db.sql(
            "SELECT user_id,reason,added_by,created_at,scope FROM blacklist WHERE active=1 AND (scope=? OR (scope='shared' AND source_tenant=? AND source_chat=?)) ORDER BY created_at DESC,user_id LIMIT ? OFFSET ?",
        ))
        .bind(&self.tenant)
        .bind(&self.tenant)
        .bind(chat)
        .bind(PAGE_SIZE)
        .bind(page * PAGE_SIZE)
        .fetch_all(&self.db.pool)
        .await?;
        let total: i64 = sqlx::query_scalar(&self.db.sql(
            "SELECT COUNT(*) FROM blacklist WHERE active=1 AND (scope=? OR (scope='shared' AND source_tenant=? AND source_chat=?))",
        ))
        .bind(&self.tenant)
        .bind(&self.tenant)
        .bind(chat)
        .fetch_one(&self.db.pool)
        .await?;
        let shared: i64 = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT COUNT(*) FROM blacklist WHERE active=1 AND scope='shared'"),
        )
        .fetch_one(&self.db.pool)
        .await?;
        let mut entries = vec![];
        for (user, reason, by, created, kind) in rows {
            entries.push(json!({
                "user": {"id": user, "name": known_name(self, user).await?},
                "reason": reason,
                "by": (by > 0).then_some(by),
                "at": created,
                "shared": kind == "shared",
            }));
        }
        Ok(json!({
            "block": verification["block_blacklist"].as_bool().unwrap_or(false),
            "rows": entries,
            "total": total,
            "shared": shared,
            "page": page,
            "size": PAGE_SIZE,
        }))
    }
}
