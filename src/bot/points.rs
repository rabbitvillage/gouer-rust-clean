//! Point queries, check-in, and administrator adjustment confirmations.
use super::{emoji, engine::Engine, lang::escape_html, settings, ui};
use crate::{
    engagement::{point_adjustments as adjustments, points as ledger},
    model::{Callback, Effect, Message},
    moderation::member_actions,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
fn t(language: &str, key: &str) -> String {
    ui::text(language, &format!("point.{key}"))
}
fn back(language: &str, chat: i64) -> Value {
    ui::button(format!("« {}", t(language, "back")), format!("pt:{chat}"))
}
pub fn command_buttons(chat: i64, language: &str) -> Value {
    json!({"inline_keyboard":[[emoji::button("points",t(language,"mine"),format!("ptself:{chat}")),emoji::button("crown",t(language,"rank"),format!("ptrank:{chat}"))],[emoji::button("check",t(language,"checkin"),format!("ptcheck:{chat}"))],[ui::home_back(language)]]})
}
pub fn handles(data: &str) -> bool {
    matches!(
        data.split(':').next(),
        Some(
            "pt" | "ptuser"
                | "ptselect"
                | "ptfind"
                | "ptedit"
                | "ptdelta"
                | "pthistory"
                | "ptrank"
                | "ptself"
                | "ptcheck"
                | "ptconfirm"
                | "ptcancel"
                | "ptstatus"
                | "ptclear"
        )
    )
}
/// How long the 清空資料 confirmation stays valid.
const CLEAR_CONFIRM_SECONDS: i64 = 300;
impl Engine {
    /// The group's title and type: live for a change, cached for a view.
    pub(crate) async fn point_group(&self, chat: i64, live: bool) -> Result<Value> {
        self.require_scope(chat).await?;
        let info = self.chat_as(chat, live).await?;
        ensure!(
            chat < 0 && matches!(info["type"].as_str(), Some("group" | "supergroup")),
            "積分功能只適用於群組。"
        );
        Ok(info)
    }
    /// The actor is in the group: live for a change (check-in), cached for a view.
    async fn point_member(&self, chat: i64, actor: i64, live: bool) -> Result<()> {
        let (group, member) = tokio::join!(
            self.point_group(chat, live),
            self.member_as(chat, actor, live)
        );
        group?;
        let member = member?;
        ensure!(
            member["user"]["id"].as_i64() == Some(actor)
                && (matches!(
                    member["status"].as_str(),
                    Some("creator" | "administrator" | "member")
                ) || (member["status"] == "restricted" && member["is_member"] == true)),
            "你目前不是這個群組的成員。"
        );
        Ok(())
    }
    /// 積分 off in the group (09-29 R63): no change is made, and no balance
    /// or ranking shown in the group.
    async fn points_on(&self, chat: i64) -> Result<()> {
        let settings: ledger::Settings = self.db.settings(&self.scope(chat), "points").await?;
        ensure!(settings.enabled, "本群尚未開啟積分功能。");
        Ok(())
    }
    /// Management rights, the group and the target member, asked at once:
    /// live when confirming an adjustment, cached for views and proposals.
    pub(crate) async fn point_target(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        live: bool,
    ) -> Result<String> {
        ensure!(target > 0, "請輸入有效的使用者識別碼。");
        let (manage, group, member) = tokio::join!(
            self.require_manage_as(chat, actor, live),
            self.point_group(chat, live),
            self.member_as(chat, target, live)
        );
        manage?;
        group?;
        let member = member?;
        ensure!(
            member["user"]["id"].as_i64() == Some(target),
            "無法確認目標成員身分。"
        );
        Ok(member_actions::name(&member["user"], target))
    }
    pub(super) async fn points_home(
        &self,
        chat: i64,
        actor: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        let (manage, info) = tokio::join!(
            self.require_manage_as(chat, actor, false),
            self.point_group(chat, false)
        );
        manage?;
        let info = info?;
        let settings: ledger::Settings = self.db.settings(&self.scope(chat), "points").await?;
        Ok(ui::menu(
            destination,
            format!(
                "{} <b>{}</b>\n<b>{}</b>\n{}：<code>{chat}</code>\n{}\n\n{}",
                emoji::text("points"),
                t(language, "title"),
                escape_html(&ui::short(info["title"].as_str().unwrap_or_default(), 80)),
                ui::text(language, "group_id"),
                ui::state(language, settings.enabled),
                t(language, "hint")
            ),
            vec![
                vec![
                    emoji::button("points", t(language, "mine"), format!("ptself:{chat}")),
                    emoji::button("crown", t(language, "rank"), format!("ptrank:{chat}")),
                ],
                vec![
                    ui::button(t(language, "select"), format!("ptselect:{chat}:0")),
                    ui::button(t(language, "find"), format!("ptfind:{chat}")),
                ],
                vec![ui::button(
                    t(language, "history"),
                    format!("pthistory:{chat}:0"),
                )],
                vec![
                    emoji::button(
                        "manage",
                        t(language, "settings"),
                        format!("m:{chat}:points"),
                    ),
                    emoji::button("check", t(language, "checkin"), format!("ptcheck:{chat}")),
                ],
                vec![ui::button(
                    format!("« {}", ui::text(language, "back")),
                    format!("manage:{chat}"),
                )],
            ],
        ))
    }
    async fn point_user_panel(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        language: &str,
    ) -> Result<Effect> {
        let name = self.point_target(chat, actor, target, false).await?;
        let balance = ledger::balance(&self.db, &self.scope(chat), target).await?;
        Ok(ui::menu(
            actor,
            format!(
                "{} <b>{}</b>\n<code>{target}</code>\n{}：<b>{balance}</b>\n{}：<code>{chat}</code>",
                emoji::text("points"),
                escape_html(&name),
                t(language, "balance"),
                ui::text(language, "group_id")
            ),
            vec![
                vec![emoji::button(
                    "edit",
                    t(language, "adjust"),
                    format!("ptedit:{chat}:{target}"),
                )],
                vec![
                    emoji::button(
                        "refresh",
                        ui::text(language, "refresh"),
                        format!("ptuser:{chat}:{target}"),
                    ),
                    back(language, chat),
                ],
            ],
        ))
    }
    fn point_receipt(&self, item: &adjustments::Adjustment, language: &str, at: i64) -> Effect {
        let state = if item.state == "pending" && item.expires <= at {
            "expired"
        } else {
            &item.state
        };
        let details = if state == "done" {
            format!(
                "{}：{} → {}",
                t(language, "balance"),
                item.before,
                item.result
            )
        } else if state == "pending" {
            format!(
                "{}：{}\n{}",
                t(language, "observed"),
                item.before,
                t(language, "confirm_hint")
            )
        } else {
            String::new()
        };
        let mut rows = vec![];
        if state == "pending" {
            rows.push(vec![
                ui::button(t(language, "confirm"), format!("ptconfirm:{}", item.id)),
                ui::button(t(language, "cancel"), format!("ptcancel:{}", item.id)),
            ]);
        }
        rows.push(vec![
            ui::button(
                t(language, "view_member"),
                format!("ptuser:{}:{}", item.scope.chat, item.target),
            ),
            back(language, item.scope.chat),
        ]);
        ui::menu(
            item.actor,
            format!(
                "🧾 <b>{}</b>\n{}：<code>{}</code>\n<b>{}</b> · <code>{}</code>\n{}：<b>{:+}</b>\n\n{}\n{}",
                t(language, "confirmation"),
                ui::text(language, "group_id"),
                item.scope.chat,
                escape_html(&item.name),
                item.target,
                t(language, "delta"),
                item.delta,
                t(language, &format!("state.{state}")),
                details
            ),
            rows,
        )
    }
    #[allow(clippy::too_many_arguments)]
    async fn point_proposal(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        delta: i64,
        request: &str,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let item = self
            .point_propose(chat, actor, target, delta, request, at)
            .await?;
        Ok(self.point_receipt(&item, language, at))
    }
    /// A manual adjustment proposed (積分增減, awaiting its confirmation):
    /// the target checked from the cache, 積分 on, recorded once per
    /// `request` (the button press, the typed message, the web click).
    pub(crate) async fn point_propose(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        delta: i64,
        request: &str,
        at: i64,
    ) -> Result<adjustments::Adjustment> {
        // A proposal: confirming it asks the platform live.
        let name = self.point_target(chat, actor, target, false).await?;
        self.points_on(chat).await?;
        adjustments::propose(
            &self.db,
            &self.scope(chat),
            actor,
            target,
            delta,
            &name,
            request,
            at,
        )
        .await
    }
    /// A proposed adjustment confirmed or cancelled by whoever proposed it:
    /// confirming a pending one asks the platform live (management rights,
    /// the group, the member) with 積分 on; cancelling asks the rights live;
    /// anything else (already done or cancelled) is a view. The record now.
    pub(crate) async fn point_decide(
        &self,
        item: &adjustments::Adjustment,
        actor: i64,
        cancel: bool,
        at: i64,
    ) -> Result<adjustments::Adjustment> {
        ensure!(item.actor == actor, "請由發起確認的管理員操作。");
        if !cancel && item.state == "pending" {
            // Includes the live management check.
            self.point_target(item.scope.chat, actor, item.target, true)
                .await?;
            self.points_on(item.scope.chat).await?;
        } else {
            self.require_manage_as(item.scope.chat, actor, cancel)
                .await?;
        }
        adjustments::confirm(&self.db, item, actor, cancel, at).await
    }
    /// 清空資料 confirmed: every member's balance and point history in the
    /// group gone, put on record (`source` "web" from the web page). The
    /// caller has asked the platform live. (Balances, entries) removed.
    pub(crate) async fn clear_points(
        &self,
        chat: i64,
        actor: i64,
        source: Option<&str>,
    ) -> Result<(u64, u64)> {
        let scope = self.scope(chat);
        let (balances, entries) = ledger::clear(&self.db, &scope).await?;
        let mut body = json!({"balances":balances,"entries":entries});
        if let Some(source) = source {
            body["source"] = json!(source);
        }
        self.db
            .audit(&scope, actor, "points_cleared", &body)
            .await?;
        Ok((balances, entries))
    }
    pub(super) async fn points_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        self.db.save_user(&self.tenant, &callback.from).await?;
        let (language, timezone) = self.db.preferences(&self.tenant, actor).await?;
        // Where the button was pressed: member self-service stays there, management
        // menus go to the actor's private chat.
        let origin = callback
            .message
            .as_ref()
            .map(|m| m.chat.id)
            .unwrap_or(actor);
        let destination = actor;
        let private = callback
            .message
            .as_ref()
            .is_some_and(|m| m.chat.kind == "private" && m.chat.id == actor);
        let parts: Vec<_> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let key = part(0)?;
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        if matches!(key, "ptconfirm" | "ptcancel" | "ptstatus") {
            ensure!(parts.len() == 2, "請在所屬群組或自己的私人對話操作。");
            let item = adjustments::get(&self.db, &self.tenant, part(1)?).await?;
            ensure!(
                ui::is_management_chat(callback, item.scope.chat),
                "請在所屬群組或自己的私人對話操作。"
            );
            ensure!(item.actor == actor, "請由發起確認的管理員操作。");
            let item = if key == "ptstatus" {
                self.require_manage_as(item.scope.chat, actor, false)
                    .await?;
                item
            } else {
                self.point_decide(&item, actor, key == "ptcancel", at)
                    .await?
            };
            effects.push(self.point_receipt(&item, &language, at));
            return Ok(effects);
        }
        let chat = part(1)?.parse::<i64>()?;
        ensure!(
            ui::is_management_chat(callback, chat),
            "請在所屬群組或自己的私人對話操作。"
        );
        if matches!(key, "ptrank" | "ptself" | "ptcheck") {
            ensure!(
                parts.len() == 2 && (private || origin == chat),
                "按鈕資料無效。"
            );
            // Check-in adds points: asked live. Balance and ranking are views.
            self.point_member(chat, actor, key == "ptcheck").await?;
            // An old message's buttons in the group do nothing with 積分 off;
            // the managers' private views stay (check-in says so itself).
            if key != "ptcheck" && !private {
                self.points_on(chat).await?;
            }
            let panel = if key == "ptrank" {
                let rank = ledger::ranking(&self.db, &self.scope(chat)).await?;
                let mut lines = vec![];
                for (i, (user, balance)) in rank.iter().enumerate() {
                    let body: Option<String> = sqlx::query_scalar(
                        &self
                            .db
                            .sql("SELECT body FROM users WHERE tenant=? AND user_id=?"),
                    )
                    .bind(&self.tenant)
                    .bind(user)
                    .fetch_optional(&self.db.pool)
                    .await?;
                    let name = body
                        .and_then(|b| serde_json::from_str::<Value>(&b).ok())
                        .map(|v| member_actions::name(&v, *user))
                        .unwrap_or_else(|| user.to_string());
                    lines.push(format!(
                        "{}. {} · <code>{user}</code>：<b>{balance}</b>",
                        i + 1,
                        escape_html(&ui::short(&name, 24))
                    ));
                }
                ui::menu(
                    origin,
                    format!(
                        "{} <b>{}</b>\n{}：<code>{chat}</code>\n\n{}",
                        emoji::text("crown"),
                        t(&language, "rank"),
                        ui::text(&language, "group_id"),
                        if lines.is_empty() {
                            t(&language, "empty")
                        } else {
                            lines.join("\n")
                        }
                    ),
                    vec![vec![
                        ui::button(t(&language, "mine"), format!("ptself:{chat}")),
                        emoji::button(
                            "refresh",
                            ui::text(&language, "refresh"),
                            format!("ptrank:{chat}"),
                        ),
                    ]],
                )
            } else {
                let note = if key == "ptcheck" {
                    let settings: ledger::Settings =
                        self.db.settings(&self.scope(chat), "points").await?;
                    ensure!(settings.enabled, "本群尚未啟用積分，無法簽到。");
                    let result =
                        ledger::checkin(&self.db, &self.scope(chat), actor, at, &settings).await?;
                    format!(
                        "{}\n{}：+{} · {}：{}",
                        t(&language, if result.added { "checked" } else { "already" }),
                        t(&language, "gained"),
                        result.gained,
                        t(&language, "streak"),
                        result.streak
                    )
                } else {
                    String::new()
                };
                let balance = ledger::balance(&self.db, &self.scope(chat), actor).await?;
                let mut panel = ui::menu(
                    origin,
                    format!(
                        "{} <b>{}</b>\n{}：<code>{chat}</code>\n{}：<code>{actor}</code>\n{}：<b>{balance}</b>\n\n{note}",
                        emoji::text("points"),
                        t(&language, "mine"),
                        ui::text(&language, "group_id"),
                        t(&language, "user"),
                        t(&language, "balance")
                    ),
                    vec![],
                );
                panel.body["reply_markup"] = command_buttons(chat, &language);
                panel
            };
            let mut panel = ui::with_back(panel, ui::home_back(&language));
            panel.body["_public"] = json!(true);
            if self.require_manage_as(chat, actor, false).await.is_ok() {
                panel.body["reply_markup"]["inline_keyboard"]
                    .as_array_mut()
                    .context("missing menu")?
                    .push(json!([back(&language, chat)]));
            }
            settings::cancel(&self.db, &self.tenant, actor).await?;
            effects.push(panel);
            return Ok(effects);
        }
        // Only the confirmed 清空資料 changes data here; the rest open views or
        // record proposals, which are checked live when confirmed.
        let clearing = key == "ptclear" && parts.len() == 3;
        self.require_manage_as(chat, actor, clearing).await?;
        let panel = match key {
            "pt" => {
                ensure!(parts.len() == 2, "按鈕資料無效。");
                self.points_home(chat, actor, actor, &language).await?
            }
            // 清空資料 (the points page): a warning first; its confirmation
            // carries when it was shown and expires.
            "ptclear" => {
                ensure!(matches!(parts.len(), 2 | 3), "按鈕資料無效。");
                self.point_group(chat, clearing).await?;
                let tr = |tw, cn, en| super::lang::choose(&language, tw, cn, en);
                match parts.get(2) {
                    None => ui::menu(
                        actor,
                        format!(
                            "⚠️ <b>{}</b>\n\n{}",
                            tr("清空資料", "清空数据", "Clear data"),
                            tr(
                                "此操作將清空本群所有成員的積分餘額與積分紀錄（含簽到連續天數），不可恢復！\n抽獎活動、邀請統計與積分設定不受影響。",
                                "此操作将清空本群所有成员的积分余额与积分记录（含签到连续天数），不可恢复！\n抽奖活动、邀请统计与积分设置不受影响。",
                                "This clears every member's balance and point history in this group (check-in streaks too) and cannot be undone.\nLotteries, invite counts and the points settings stay.",
                            )
                        ),
                        vec![vec![
                            ui::button(
                                format!("✅ {}", tr("確認", "确认", "Confirm")),
                                format!("ptclear:{chat}:{at}"),
                            ),
                            ui::button(
                                format!("❌ {}", tr("取消", "取消", "Cancel")),
                                format!("m:{chat}:points"),
                            ),
                        ]],
                    ),
                    Some(shown) => {
                        let shown: i64 = shown.parse().context("按鈕資料無效。")?;
                        ensure!(
                            shown <= at + 60 && at - shown <= CLEAR_CONFIRM_SECONDS,
                            "確認已逾時，請重新按「清空資料」。"
                        );
                        let scope = self.scope(chat);
                        let (balances, _) = self.clear_points(chat, actor, None).await?;
                        effects[0] = Effect::new(
                            "answerCallbackQuery",
                            json!({"callback_query_id":callback.id,"text":format!(
                                "{} {balances} {}",
                                tr("已清空", "已清空", "Cleared"),
                                tr("位成員的積分。", "位成员的积分。", "members' points.")
                            )}),
                        );
                        settings::panel_in(&self.db, &scope, "points", actor, &language).await?
                    }
                }
            }
            "ptuser" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                self.point_user_panel(chat, actor, part(2)?.parse()?, &language)
                    .await?
            }
            "ptselect" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                self.point_group(chat, false).await?;
                let page = part(2)?.parse::<usize>()?;
                let recent =
                    member_actions::recent(&self.db, &self.scope(chat), actor, self.bot_id, page)
                        .await?;
                let mut rows: Vec<_> = recent
                    .iter()
                    .take(8)
                    .map(|(id, name)| {
                        vec![ui::button(
                            format!("{} · {id}", ui::short(name, 28)),
                            format!("ptuser:{chat}:{id}"),
                        )]
                    })
                    .collect();
                let mut nav = vec![];
                if page > 0 {
                    nav.push(ui::button(
                        ui::text(&language, "member.previous"),
                        format!("ptselect:{chat}:{}", page - 1),
                    ));
                }
                if recent.len() > 8 {
                    nav.push(ui::button(
                        ui::text(&language, "member.next"),
                        format!("ptselect:{chat}:{}", page + 1),
                    ));
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                rows.push(vec![
                    ui::button(t(&language, "find"), format!("ptfind:{chat}")),
                    back(&language, chat),
                ]);
                ui::menu(
                    actor,
                    format!(
                        "{} <b>{}</b>\n{}",
                        emoji::text("members"),
                        t(&language, "select"),
                        ui::text(&language, "member.recent_hint")
                    ),
                    rows,
                )
            }
            "ptfind" => {
                ensure!(parts.len() == 2, "按鈕資料無效。");
                self.point_group(chat, false).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat,
                        module: "point_ui".into(),
                        field: "target".into(),
                        sub: None,
                    },
                    at,
                )
                .await?;
                ui::menu(
                    actor,
                    format!(
                        "{}{}",
                        ui::text(&language, "member.find_hint"),
                        ui::input_hint(&language, destination)
                    ),
                    vec![vec![back(&language, chat)]],
                )
            }
            "ptedit" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                let target = part(2)?.parse()?;
                let name = self.point_target(chat, actor, target, false).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat,
                        module: "point_ui".into(),
                        field: format!("delta:{target}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let mut rows: Vec<_> = [10, 50, 100, -10, -50, -100]
                    .chunks(3)
                    .map(|chunk| {
                        chunk
                            .iter()
                            .map(|n| {
                                ui::button(format!("{n:+}"), format!("ptdelta:{chat}:{target}:{n}"))
                            })
                            .collect()
                    })
                    .collect();
                rows.push(vec![ui::button(
                    t(&language, "cancel_input"),
                    format!("ptuser:{chat}:{target}"),
                )]);
                ui::menu(
                    actor,
                    format!(
                        "{} <b>{}</b>\n{} · <code>{target}</code>\n{}",
                        emoji::text("edit"),
                        t(&language, "adjust"),
                        escape_html(&name),
                        format_args!(
                            "{}{}",
                            t(&language, "input_hint"),
                            ui::input_hint(&language, destination)
                        )
                    ),
                    rows,
                )
            }
            "ptdelta" => {
                ensure!(parts.len() == 4, "按鈕資料無效。");
                self.point_proposal(
                    chat,
                    actor,
                    part(2)?.parse()?,
                    part(3)?.parse()?,
                    &callback.id,
                    &language,
                    at,
                )
                .await?
            }
            "pthistory" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                let page = part(2)?.parse::<usize>()?;
                let items = adjustments::history(&self.db, &self.scope(chat), actor, page).await?;
                let zone = timezone.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
                let mut rows: Vec<_> = items
                    .iter()
                    .take(8)
                    .map(|i| {
                        vec![ui::button(
                            format!(
                                "{} {} · {:+} · {}",
                                if i.state == "done" {
                                    "✓"
                                } else if i.state == "cancelled" {
                                    "✕"
                                } else {
                                    "○"
                                },
                                chrono::DateTime::from_timestamp(i.created, 0)
                                    .map(|d| d
                                        .with_timezone(&zone)
                                        .format("%m/%d %H:%M")
                                        .to_string())
                                    .unwrap_or_default(),
                                i.delta,
                                ui::short(&i.name, 20)
                            ),
                            format!("ptstatus:{}", i.id),
                        )]
                    })
                    .collect();
                let mut nav = vec![];
                if page > 0 {
                    nav.push(ui::button(
                        ui::text(&language, "member.previous"),
                        format!("pthistory:{chat}:{}", page - 1),
                    ));
                }
                if items.len() > 8 {
                    nav.push(ui::button(
                        ui::text(&language, "member.next"),
                        format!("pthistory:{chat}:{}", page + 1),
                    ));
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                rows.push(vec![back(&language, chat)]);
                ui::menu(
                    actor,
                    format!(
                        "🧾 <b>{}</b>\n{}",
                        t(&language, "history"),
                        t(
                            &language,
                            if items.is_empty() {
                                "empty"
                            } else {
                                "history_hint"
                            }
                        )
                    ),
                    rows,
                )
            }
            _ => anyhow::bail!("按鈕資料無效。"),
        };
        if !matches!(key, "ptfind" | "ptedit") {
            settings::cancel(&self.db, &self.tenant, actor).await?;
        }
        effects.push(panel);
        Ok(effects)
    }
    pub(super) async fn points_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = message.from.as_ref().context("缺少操作者。")?.id;
        ensure!(
            session.accepts(message, self.bot_id),
            "請在所屬群組或自己的私人對話操作。"
        );
        // A typed target opens a panel, a typed amount records a proposal.
        self.require_manage_as(session.chat, actor, false).await?;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let panel = if session.field == "target" {
            let target = if let Some(origin) = message.extra.get("forward_origin") {
                (origin["type"] == "user")
                    .then(|| origin["sender_user"]["id"].as_i64())
                    .flatten()
            } else {
                message.text().trim().parse::<i64>().ok()
            }
            .context("請輸入成員數字編號，或轉傳可辨識來源的成員訊息。")?;
            self.point_user_panel(session.chat, actor, target, &language)
                .await?
        } else {
            let target = session
                .field
                .strip_prefix("delta:")
                .context("無效的積分輸入。")?
                .parse()?;
            self.point_proposal(
                session.chat,
                actor,
                target,
                message.text().trim().parse()?,
                &format!("input:{actor}:{}:{}", message.chat.id, message.message_id),
                &language,
                at,
            )
            .await?
        };
        settings::cancel(&self.db, &self.tenant, actor).await?;
        Ok(vec![panel])
    }
}
