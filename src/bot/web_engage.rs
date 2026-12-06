//! 網頁後台「D 互動」(1.1 補五十五, 10-21): what the web page's 積分管理,
//! 邀請連結名單, 統計報表 and 反應測試 ask of the bot. Each is the bot's own
//! function behind the bot's own checks, so the page is another face, not
//! another logic: a view checks with the cached member records
//! (`require_manage_view`, and `point_group` where the bot asks it); a change
//! goes through the function Telegram's button calls (`point_propose`,
//! `point_decide`, `clear_points`, `clear_invites`, `reset_invites`,
//! `create_reaction`, `reaction_propose`, `reaction_decide`,
//! `reaction_remove`), which asks the platform live, and waits while a
//! group's upgrade moves its data (`gate`). What is queued for Telegram is
//! queued as the bot queues it; the page says "queued", not "done".
use super::{engine::Engine, reaction as rx};
use crate::{
    db::now,
    engagement::{
        invites, point_adjustments as adjustments, points as ledger,
        stats::{self, Report},
    },
    model::User,
    moderation::{member_actions, reaction},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

/// Rows a page of the web's lists holds at most.
pub const PAGE_MAX: usize = 100;
/// A proposal's actions on one test the page lists (the bot shows five).
pub const ACTIONS_SHOWN: i64 = 20;

/// A click's own id as the bot's de-duplication takes it: `web:<…>`, at most
/// 80 characters (the page sends `web:<uuid>`, the same on a retry).
pub fn web_request(request: &str) -> Result<String> {
    let request = request.trim();
    ensure!(
        !request.is_empty() && request.chars().count() <= 80,
        "無效的選項。"
    );
    Ok(if request.starts_with("web:") {
        request.to_owned()
    } else {
        format!("web:{request}")
    })
}
/// An adjustment as the page shows it; a pending one past its time is
/// `expired`, as the bot's receipt says.
pub fn adjustment_json(item: &adjustments::Adjustment, at: i64) -> Value {
    let state = if item.state == "pending" && item.expires <= at {
        "expired"
    } else {
        item.state.as_str()
    };
    json!({
        "id": item.id,
        "actor": item.actor,
        "target": item.target,
        "name": item.name,
        "delta": item.delta,
        "before": item.before,
        "result": item.result,
        "state": state,
        "created": item.created,
        "expires": item.expires,
        "confirmed": item.confirmed,
    })
}

impl Engine {
    /// 積分管理: the group's members with points, most first (searched by
    /// number, name or @username), whether 積分 is on, and the page.
    pub async fn web_points(
        &self,
        chat: i64,
        actor: i64,
        query: &str,
        page: usize,
        size: usize,
    ) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        self.point_group(chat, false).await?;
        let scope = self.scope(chat);
        let settings: ledger::Settings = self.db.settings(&scope, "points").await?;
        let size = size.clamp(1, PAGE_MAX);
        let (rows, total) =
            ledger::list_balances(&self.db, &scope, query, page.saturating_mul(size), size).await?;
        Ok(json!({
            "enabled": settings.enabled,
            "rows": rows,
            "total": total,
            "page": page,
            "size": size,
        }))
    }
    /// One member's balance, for an adjustment: the member as the bot finds
    /// them (`point_target`, from the cache; the bot's refusal otherwise).
    pub async fn web_point_member(&self, chat: i64, actor: i64, target: i64) -> Result<Value> {
        let name = self.point_target(chat, actor, target, false).await?;
        let balance = ledger::balance(&self.db, &self.scope(chat), target).await?;
        Ok(json!({"user": target, "name": name, "balance": balance}))
    }
    /// 最近成員 (the bot's 選擇成員): who spoke or came and went lately, eight
    /// a page, and whether there are more.
    pub async fn web_point_recent(&self, chat: i64, actor: i64, page: usize) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        self.point_group(chat, false).await?;
        let recent =
            member_actions::recent(&self.db, &self.scope(chat), actor, self.bot_id, page).await?;
        let more = recent.len() > 8;
        let rows: Vec<Value> = recent
            .into_iter()
            .take(8)
            .map(|(user, name)| json!({"user": user, "name": name}))
            .collect();
        Ok(json!({"rows": rows, "more": more, "page": page}))
    }
    /// 加減積分 from the page: the bot's proposal, recorded once per click.
    pub async fn web_point_propose(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        delta: i64,
        request: &str,
        at: i64,
    ) -> Result<adjustments::Adjustment> {
        let request = web_request(request)?;
        let _guard = self.gate.read().await;
        self.point_propose(chat, actor, target, delta, &request, at)
            .await
    }
    /// A proposal of this group confirmed or cancelled by its proposer, as
    /// the bot's ✓／✕ buttons do.
    pub async fn web_point_decide(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        cancel: bool,
        at: i64,
    ) -> Result<adjustments::Adjustment> {
        let _guard = self.gate.read().await;
        let item = adjustments::get(&self.db, &self.tenant, id).await?;
        ensure!(item.scope.chat == chat, "找不到積分調整紀錄。");
        self.point_decide(&item, actor, cancel, at).await
    }
    /// 群組調整紀錄: every manager's adjustments in the group, newest first,
    /// each with who proposed it.
    pub async fn web_point_history(
        &self,
        chat: i64,
        actor: i64,
        page: usize,
        size: usize,
    ) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let size = size.clamp(1, PAGE_MAX);
        let (items, total) =
            adjustments::history_all(&self.db, &self.scope(chat), page.saturating_mul(size), size)
                .await?;
        let actors: Vec<i64> = items.iter().map(|i| i.actor).collect();
        let names = stats::names(&self.db, &self.tenant, &actors).await?;
        let rows: Vec<Value> = items
            .iter()
            .zip(names)
            .map(|(item, name)| {
                let mut row = adjustment_json(item, at);
                row["actor_name"] = json!(name);
                row["mine"] = json!(item.actor == actor);
                row
            })
            .collect();
        Ok(json!({"rows": rows, "total": total, "page": page, "size": size}))
    }
    /// 清空資料 from the page: asked live (rights and the group), then the
    /// bot's own clearing. (Balances, entries) removed.
    pub async fn web_points_clear(&self, chat: i64, actor: i64) -> Result<(u64, u64)> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.point_group(chat, true).await?;
        self.clear_points(chat, actor, Some("web")).await
    }

    /// 邀請連結名單: the module's state, the summary (links made, members
    /// counted) and the members with a link or an invite, most invites
    /// first.
    pub async fn web_invites(
        &self,
        chat: i64,
        actor: i64,
        query: &str,
        page: usize,
        size: usize,
    ) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let scope = self.scope(chat);
        let settings: invites::Settings = self.db.settings(&scope, "invite").await?;
        let (links, invited) = invites::summary(&self.db, &scope).await?;
        let size = size.clamp(1, PAGE_MAX);
        let (rows, total) =
            invites::inviters(&self.db, &scope, query, page.saturating_mul(size), size).await?;
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|row| {
                let mut value = json!(row);
                value["expired"] =
                    json!(row.link.is_some() && row.expires > 0 && row.expires <= at);
                value
            })
            .collect();
        Ok(json!({
            "enabled": settings.enabled,
            "notify": settings.notify,
            "expire_days": settings.expire_days,
            "member_limit": settings.member_limit,
            "links": links,
            "invited": invited,
            "rows": rows,
            "total": total,
            "page": page,
            "size": size,
        }))
    }
    /// 清空資料 (invites) from the page: the bot's own, asked live.
    pub async fn web_invites_clear(&self, chat: i64, actor: i64) -> Result<()> {
        let _guard = self.gate.read().await;
        self.clear_invites(chat, actor, Some("web")).await
    }
    /// 重置連結 from the page: the bot's own, asked live; the revoking is
    /// queued once per click (jobs `{tenant}:web:invrevoke:{chat}:{click}`).
    /// How many links are being revoked.
    pub async fn web_invites_reset(
        &self,
        chat: i64,
        actor: i64,
        request: &str,
        at: i64,
    ) -> Result<usize> {
        let request = web_request(request)?;
        let _guard = self.gate.read().await;
        let jobs = format!(
            "{}:web:invrevoke:{chat}:{}",
            self.tenant,
            reaction::key(&request)
        );
        self.reset_invites(chat, actor, &jobs, Some("web"), at)
            .await
    }
    /// 匯出 from the page: the bot's CSV (with its byte-order mark), and the
    /// download put on record (the names in it are members' data).
    pub async fn web_invites_export(&self, chat: i64, actor: i64) -> Result<(String, usize)> {
        self.require_manage_view(chat, actor, now()).await?;
        let scope = self.scope(chat);
        let csv = invites::export(&self.db, &scope).await?;
        let rows = csv.lines().count().saturating_sub(1);
        self.db
            .audit(
                &scope,
                actor,
                "invite_exported",
                &json!({"rows": rows, "source": "web"}),
            )
            .await?;
        Ok((format!("\u{feff}{csv}"), rows))
    }

    /// 統計報表: one report's figures, as the bot's /stats pages count them.
    pub async fn web_stats(
        &self,
        chat: i64,
        actor: i64,
        report: Report,
        at: i64,
    ) -> Result<stats::ReportData> {
        self.require_manage_view(chat, actor, at).await?;
        stats::report_data(&self.db, &self.scope(chat), self.bot_id, report, at).await
    }

    /// 反應測試紀錄: ten tests a page, newest first, each with its state in
    /// the bot's words and how its answers went.
    pub async fn web_reactions(
        &self,
        chat: i64,
        actor: i64,
        page: usize,
        language: &str,
    ) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let scope = self.scope(chat);
        let tests = reaction::list(&self.db, &scope, page).await?;
        let total = reaction::count(&self.db, &scope).await?;
        let mut rows = Vec::with_capacity(tests.len());
        for test in &tests {
            let answers = reaction::answers(&self.db, test).await?;
            rows.push(json!({
                "id": test.id,
                "short": test.id.chars().take(8).collect::<String>(),
                "state": test.state,
                "label": rx::status(language, &test.state),
                "started_ms": test.started_ms,
                "closes_ms": test.closes_ms,
                "answers": answers.len(),
                "correct": answers.iter().filter(|a| a.correct).count(),
                "suspects": answers.iter().filter(|a| reaction::suspect(a)).count(),
            }));
        }
        let open = tests
            .iter()
            .any(|t| matches!(t.state.as_str(), "queued" | "active"));
        Ok(json!({
            "rows": rows,
            "page": page,
            "size": 10,
            "total": total,
            "open": open,
        }))
    }
    /// 在本群發起測試 from the page: the bot's own start (asked live, the bot
    /// an administrator, a group), its question in the person's bot language,
    /// queued once per click.
    pub async fn start_reaction_test(
        &self,
        chat: i64,
        person: &User,
        request: &str,
        at: i64,
    ) -> Result<reaction::Test> {
        let request = web_request(request)?;
        let (language, _) = self.db.preferences(&self.tenant, person.id).await?;
        let _guard = self.gate.read().await;
        self.create_reaction(chat, person, &language, &request, at)
            .await
    }
    /// A test of this group, not deleted.
    async fn web_test(&self, chat: i64, id: &str) -> Result<reaction::Test> {
        let test = reaction::get(&self.db, &self.tenant, id).await?;
        ensure!(test.scope.chat == chat, "測試不存在。");
        ensure!(test.state != "removed", "這筆反應測試紀錄已刪除。");
        Ok(test)
    }
    /// One test's record: its question, every answer (fastest first) with
    /// the suspects marked, whether it may be deleted, and the person's own
    /// proposals on it.
    pub async fn web_reaction(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        language: &str,
    ) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let test = self.web_test(chat, id).await?;
        let answers = reaction::answers(&self.db, &test).await?;
        let rows: Vec<Value> = answers
            .iter()
            .enumerate()
            .map(|(i, a)| {
                json!({
                    "rank": i + 1,
                    "user": a.user,
                    "name": a.name,
                    "elapsed_ms": (a.elapsed_ms >= 0).then_some(a.elapsed_ms),
                    "correct": a.correct,
                    "suspect": reaction::suspect(a),
                })
            })
            .collect();
        let suspects = answers.iter().filter(|a| reaction::suspect(a)).count();
        let ids: Vec<String> = sqlx::query_scalar(&self.db.sql(
            "SELECT id FROM reaction_actions WHERE tenant=? AND test_id=? AND actor=? ORDER BY expires_at DESC LIMIT ?",
        ))
        .bind(&self.tenant)
        .bind(&test.id)
        .bind(actor)
        .bind(ACTIONS_SHOWN)
        .fetch_all(&self.db.pool)
        .await?;
        let at = now();
        let mut actions = Vec::with_capacity(ids.len());
        for id in ids {
            let action = reaction::action(&self.db, &self.tenant, &id).await?;
            actions.push(json!({
                "id": action.id,
                "kind": action.kind,
                "state": action.state,
                "label": rx::status(language, &action.state),
                "targets": action.targets.len(),
                "expires": action.expires,
                "open": action.state == "pending" && action.expires > at,
            }));
        }
        let question = &test.question;
        Ok(json!({
            "id": test.id,
            "short": test.id.chars().take(8).collect::<String>(),
            "state": test.state,
            "label": rx::status(language, &test.state),
            "question": {
                "a": question.a,
                "b": question.b,
                "answer": question.choices.get(question.correct),
                "choices": question.choices,
            },
            "started_ms": test.started_ms,
            "closes_ms": test.closes_ms,
            "answers": rows,
            "summary": {
                "answers": answers.len(),
                "correct": answers.iter().filter(|a| a.correct).count(),
                "suspects": suspects,
            },
            "removable": reaction::removable(&test),
            "proposable": test.state == "closed" && suspects > 0,
            "actions": actions,
        }))
    }
    /// 檢視封禁／加入共享黑名單 from the page: the bot's proposal for the
    /// suspects (`target` "all" or one number), with each target's answer.
    #[allow(clippy::too_many_arguments)]
    pub async fn web_reaction_propose(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        kind: &str,
        target: &str,
        request: &str,
        at: i64,
    ) -> Result<Value> {
        let request = web_request(request)?;
        ensure!(
            matches!(kind, "ban" | "blacklist")
                && (target == "all" || target.parse::<i64>().is_ok_and(|t| t > 0)),
            "測試尚未結束或處置無效。"
        );
        let _guard = self.gate.read().await;
        let test = self.web_test(chat, id).await?;
        let action = self
            .reaction_propose(&test, actor, kind, target, &request, at)
            .await?;
        let answers = reaction::answers(&self.db, &test).await?;
        let targets: Vec<Value> = action
            .targets
            .iter()
            .map(|user| {
                let answer = answers.iter().find(|a| a.user == *user);
                json!({
                    "user": user,
                    "name": answer.map(|a| a.name.as_str()).unwrap_or_default(),
                    "elapsed_ms": answer.map(|a| a.elapsed_ms),
                })
            })
            .collect();
        Ok(json!({
            "id": action.id,
            "kind": action.kind,
            "state": action.state,
            "expires": action.expires,
            "targets": targets,
        }))
    }
    /// A proposal of this group's test, its proposer's to decide.
    async fn web_action(&self, chat: i64, id: &str) -> Result<reaction::Action> {
        let action = reaction::action(&self.db, &self.tenant, id).await?;
        ensure!(action.test.scope.chat == chat, "確認紀錄不存在。");
        self.require_scope(chat).await?;
        Ok(action)
    }
    /// 確認處理以上名單／取消 from the page: the bot's own (the proposer only;
    /// confirming asks the platform live and queues each ban or entry).
    pub async fn web_reaction_decide(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        cancel: bool,
        at: i64,
    ) -> Result<()> {
        let _guard = self.gate.read().await;
        let action = self.web_action(chat, id).await?;
        self.reaction_decide(&action, actor, cancel, at).await
    }
    /// 處理狀態: the proposal's state and each target's job, in the bot's
    /// words; the proposer's only, as in Telegram.
    pub async fn web_reaction_action(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        language: &str,
    ) -> Result<Value> {
        let action = self.web_action(chat, id).await?;
        ensure!(action.actor == actor, "請由發起確認的管理員操作。");
        self.require_manage_view(chat, actor, now()).await?;
        let states = reaction::action_status(&self.db, &action).await?;
        let answers = reaction::answers(&self.db, &action.test).await?;
        // As the bot's 處理狀態 counts them, in its order.
        let counts: Vec<Value> = [
            "pending",
            "running",
            "delivered",
            "done",
            "failed",
            "uncertain",
            "cancelled",
        ]
        .into_iter()
        .filter_map(|value| {
            let count = states.iter().filter(|(_, state, _)| state == value).count();
            (count > 0).then(
                || json!({"state": value, "label": rx::status(language, value), "count": count}),
            )
        })
        .collect();
        let targets: Vec<Value> = states
            .iter()
            .map(|(user, state, error)| {
                json!({
                    "user": user,
                    "name": answers.iter().find(|a| a.user == *user).map(|a| a.name.as_str()).unwrap_or_default(),
                    "state": state,
                    "label": rx::status(language, state),
                    "error": (!error.is_empty()).then_some(error),
                })
            })
            .collect();
        let finished = !states
            .iter()
            .any(|(_, state, _)| matches!(state.as_str(), "pending" | "running"));
        Ok(json!({
            "id": action.id,
            "test": action.test.id,
            "kind": action.kind,
            "state": action.state,
            "label": rx::status(language, &action.state),
            "expires": action.expires,
            "counts": counts,
            "targets": targets,
            "finished": finished,
        }))
    }
    /// 刪除紀錄 from the page: the bot's own (asked live; refused while a
    /// proposal or its jobs are still under way).
    pub async fn web_reaction_remove(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        at: i64,
    ) -> Result<()> {
        let _guard = self.gate.read().await;
        let test = reaction::get(&self.db, &self.tenant, id).await?;
        ensure!(test.scope.chat == chat, "測試不存在。");
        self.reaction_remove(&test, actor, at).await
    }
}
