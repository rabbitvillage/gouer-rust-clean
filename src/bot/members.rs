//! Member selection in the originating chat with explicit moderation confirmations.
use super::{emoji, engine::Engine, lang::escape_html, settings, ui};
use crate::{
    model::{Callback, Effect, Message},
    moderation::{manual, member_actions as actions},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

fn t(language: &str, key: &str) -> String {
    ui::text(language, &format!("member.{key}"))
}
fn back(language: &str, chat: i64) -> Value {
    ui::button(
        format!("« {}", t(language, "back")),
        format!("members:{chat}:0"),
    )
}
/// A member action's length as the member panels say it (`permanent` for a
/// ban without one; nothing for an action that has none).
pub(crate) fn duration(language: &str, kind: &str, seconds: i64) -> String {
    if seconds == 0 {
        return if kind == "ban" {
            t(language, "permanent")
        } else {
            String::new()
        };
    }
    for (unit, divisor) in [("days", 86400), ("hours", 3600), ("minutes", 60)] {
        if seconds % divisor == 0 {
            return format!("{} {}", seconds / divisor, t(language, unit));
        }
    }
    format!("{seconds} {}", t(language, "seconds"))
}
pub fn handles(data: &str) -> bool {
    matches!(
        data.split(':').next(),
        Some(
            "members"
                | "member"
                | "memberfind"
                | "memberdo"
                | "membertime"
                | "memberhistory"
                | "memberconfirm"
                | "membercancel"
                | "memberstatus"
        )
    )
}
impl Engine {
    pub(super) async fn member_list(
        &self,
        chat: i64,
        actor: i64,
        destination: i64,
        language: &str,
        page: usize,
    ) -> Result<Effect> {
        // A view: management rights and the chat from the short-lived cache.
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
        let recent = actions::recent(&self.db, &self.scope(chat), actor, self.bot_id, page).await?;
        let mut rows: Vec<_> = recent
            .iter()
            .take(8)
            .map(|(id, name)| {
                vec![ui::button(
                    format!("👤 {} · {id}", ui::short(name, 28)),
                    format!("member:{chat}:{id}"),
                )]
            })
            .collect();
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button(
                t(language, "previous"),
                format!("members:{chat}:{}", page - 1),
            ));
        }
        if recent.len() > 8 {
            nav.push(ui::button(
                t(language, "next"),
                format!("members:{chat}:{}", page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.extend([
            vec![
                ui::button(
                    format!("🔎 {}", t(language, "find")),
                    format!("memberfind:{chat}"),
                ),
                ui::button(
                    format!("📋 {}", t(language, "history")),
                    format!("memberhistory:{chat}:0"),
                ),
            ],
            vec![emoji::button(
                "information",
                ui::text(language, "information"),
                format!("ginfo:{chat}"),
            )],
            vec![ui::button(
                format!("« {}", ui::text(language, "back")),
                format!("manage:{chat}"),
            )],
        ]);
        Ok(ui::menu(
            destination,
            format!(
                "{} <b>{}</b>\n<b>{}</b>\n{}：<code>{chat}</code>\n\n{}\n{}",
                emoji::text("members"),
                t(language, "title"),
                escape_html(&ui::short(info["title"].as_str().unwrap_or_default(), 80)),
                ui::text(language, "group_id"),
                t(language, "recent_hint"),
                if recent.is_empty() {
                    t(language, "empty")
                } else {
                    t(language, "choose")
                }
            ),
            rows,
        ))
    }
    async fn member_panel(
        &self,
        chat: i64,
        actor: i64,
        target: i64,
        language: &str,
    ) -> Result<Effect> {
        // A view: every lookup from the short-lived cache, all at once. The
        // buttons it offers are checked live again when confirmed.
        let card = actions::card(self, chat, actor, target).await?;
        let mut rows = vec![];
        let buttons: Vec<_> = card
            .actions
            .iter()
            .map(|kind| {
                ui::button(
                    t(language, kind),
                    if actions::timed(kind, card.supergroup) {
                        format!("membertime:{chat}:{target}:{kind}")
                    } else {
                        format!("memberdo:{chat}:{target}:{kind}:0")
                    },
                )
            })
            .collect();
        rows.extend(buttons.chunks(2).map(|r| r.to_vec()));
        let notice = if rows.is_empty() {
            t(language, "protected")
        } else {
            t(language, "action_hint")
        };
        rows.push(vec![emoji::button(
            "points",
            ui::text(language, "point.open"),
            format!("ptuser:{chat}:{target}"),
        )]);
        rows.push(vec![
            emoji::button(
                "refresh",
                ui::text(language, "refresh"),
                format!("member:{chat}:{target}"),
            ),
            back(language, chat),
        ]);
        Ok(ui::menu(
            actor,
            format!(
                "👤 <b>{}</b>\n{}：<code>{target}</code>\n{}：{}\n{}：<code>{chat}</code>\n\n{}",
                escape_html(&card.name),
                t(language, "user_id"),
                t(language, "status"),
                ui::member_status(language, &card.status),
                ui::text(language, "group_id"),
                notice
            ),
            rows,
        ))
    }
    async fn member_action_panel(
        &self,
        item: &actions::Action,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let state = if item.state == "pending" && item.expires <= at {
            "expired"
        } else {
            item.state.as_str()
        };
        let mut detail = t(language, &format!("state.{state}"));
        if state == "confirmed" {
            let jobs = actions::jobs(&self.db, item).await?;
            detail = t(language, "queued");
            for (i, (state, result)) in jobs.iter().enumerate() {
                let valid = serde_json::from_str::<Value>(result)
                    .ok()
                    .is_some_and(|v| v["response"] == true);
                let state = if state == "done" && !valid {
                    "uncertain"
                } else {
                    state
                };
                let label = if item.kind == "kick" && i == 1 {
                    t(language, "kick_release")
                } else {
                    t(language, &item.kind)
                };
                detail.push_str(&format!(
                    "\n{label}：{}",
                    t(language, &format!("job.{state}"))
                ));
            }
            if jobs.iter().any(|(s, _)| s == "uncertain") {
                detail.push_str(&format!("\n{}", t(language, "uncertain_hint")));
            }
        }
        let mut rows = vec![];
        if state == "pending" {
            rows.push(vec![ui::button(
                format!("✓ {}", t(language, "confirm")),
                format!("memberconfirm:{}", item.id),
            )]);
            rows.push(vec![ui::button(
                format!("✕ {}", t(language, "cancel")),
                format!("membercancel:{}", item.id),
            )]);
        } else {
            rows.push(vec![emoji::button(
                "refresh",
                ui::text(language, "refresh"),
                format!("memberstatus:{}", item.id),
            )]);
        }
        rows.push(vec![
            ui::button(
                t(language, "target_back"),
                format!("member:{}:{}", item.scope.chat, item.target),
            ),
            back(language, item.scope.chat),
        ]);
        let note = match item.kind.as_str() {
            "kick" => t(language, "kick_hint"),
            "unmute" => t(language, "unmute_hint"),
            "ban" if item.seconds == 0 => t(language, "ban_hint"),
            _ => String::new(),
        };
        Ok(ui::menu(
            item.actor,
            format!(
                "📋 <b>{}</b>\n<b>{}</b> · <code>{}</code>\n{}：<b>{}</b> · <code>{}</code>\n{}：<b>{}</b> {}\n{}\n\n{}",
                t(language, "confirmation"),
                escape_html(&item.chat_label),
                item.scope.chat,
                t(language, "target"),
                escape_html(&item.target_label),
                item.target,
                t(language, "action"),
                t(language, &item.kind),
                duration(language, &item.kind, item.seconds),
                note,
                detail
            ),
            rows,
        ))
    }
    pub(super) async fn member_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        self.db.save_user(&self.tenant, &callback.from).await?;
        let (language, timezone) = self.db.preferences(&self.tenant, actor).await?;
        // Member management menus live in the actor's private chat.
        let destination = actor;
        let parts: Vec<_> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let key = part(0)?;
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        if matches!(key, "memberconfirm" | "membercancel" | "memberstatus") {
            ensure!(parts.len() == 2, "請在所屬群組或自己的私人對話操作。");
            let item = actions::get(&self.db, &self.tenant, part(1)?).await?;
            ensure!(
                ui::is_management_chat(callback, item.scope.chat),
                "請在所屬群組或自己的私人對話操作。"
            );
            ensure!(item.actor == actor, "請由發起確認的管理員操作。");
            // Confirming or cancelling checks management rights live itself.
            self.require_manage_as(item.scope.chat, actor, false)
                .await?;
            let item = if key == "memberstatus" {
                item
            } else {
                actions::confirm(self, &item.id, actor, key == "membercancel", at).await?
            };
            effects.push(self.member_action_panel(&item, &language, at).await?);
            return Ok(effects);
        }
        let chat = part(1)?.parse()?;
        ensure!(
            ui::is_management_chat(callback, chat),
            "請在所屬群組或自己的私人對話操作。"
        );
        // Every key below opens a view or records a proposal; the action
        // itself is checked live when it is confirmed.
        self.require_manage_as(chat, actor, false).await?;
        let panel = match key {
            "members" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                let panel = self
                    .member_list(chat, actor, actor, &language, part(2)?.parse()?)
                    .await?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                panel
            }
            "member" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                let panel = self
                    .member_panel(chat, actor, part(2)?.parse()?, &language)
                    .await?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                panel
            }
            "memberfind" => {
                ensure!(parts.len() == 2, "按鈕資料無效。");
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat,
                        module: "members".into(),
                        field: "target".into(),
                        sub: None,
                    },
                    at,
                )
                .await?;
                ui::menu(
                    actor,
                    format!(
                        "🔎 <b>{}</b>\n{}",
                        t(&language, "find"),
                        format_args!(
                            "{}{}",
                            t(&language, "find_hint"),
                            ui::input_hint(&language, destination)
                        )
                    ),
                    vec![vec![back(&language, chat)]],
                )
            }
            "membertime" => {
                ensure!(
                    parts.len() == 4 || (parts.len() == 5 && part(4)? == "custom"),
                    "按鈕資料無效。"
                );
                let target = part(2)?.parse()?;
                let kind = part(3)?;
                ensure!(matches!(kind, "mute" | "ban"), "成員操作或時間無效。");
                actions::authorize_view(self, chat, actor, target, kind, 60).await?;
                let mut rows = vec![];
                if parts.len() == 5 {
                    settings::save_session(
                        &self.db,
                        &self.tenant,
                        actor,
                        &settings::Session {
                            origin: ui::callback_origin(callback, self.bot_id),
                            chat,
                            module: "members".into(),
                            field: format!("{target}:{kind}"),
                            sub: None,
                        },
                        at,
                    )
                    .await?;
                } else {
                    settings::cancel(&self.db, &self.tenant, actor).await?;
                    let buttons: Vec<_> = [300, 3600, 86400, 604800]
                        .into_iter()
                        .map(|seconds| {
                            ui::button(
                                duration(&language, kind, seconds),
                                format!("memberdo:{chat}:{target}:{kind}:{seconds}"),
                            )
                        })
                        .collect();
                    rows.extend(buttons.chunks(2).map(|r| r.to_vec()));
                    if kind == "ban" {
                        rows.push(vec![ui::button(
                            t(&language, "permanent"),
                            format!("memberdo:{chat}:{target}:ban:0"),
                        )]);
                    }
                    rows.push(vec![ui::button(
                        t(&language, "custom"),
                        format!("membertime:{chat}:{target}:{kind}:custom"),
                    )]);
                }
                rows.push(vec![ui::button(
                    format!("« {}", t(&language, "target_back")),
                    format!("member:{chat}:{target}"),
                )]);
                ui::menu(
                    actor,
                    format!(
                        "⏱ <b>{} · {}</b>\n{}：<code>{target}</code>\n{}",
                        t(&language, kind),
                        t(&language, "duration"),
                        t(&language, "target"),
                        format_args!(
                            "{}{}",
                            t(
                                &language,
                                if parts.len() == 5 {
                                    "duration_hint"
                                } else {
                                    "duration_choose"
                                }
                            ),
                            if parts.len() == 5 {
                                ui::input_hint(&language, destination)
                            } else {
                                ""
                            }
                        )
                    ),
                    rows,
                )
            }
            "memberdo" => {
                ensure!(parts.len() == 5, "按鈕資料無效。");
                let item = actions::propose(
                    self,
                    chat,
                    actor,
                    part(2)?.parse()?,
                    part(3)?,
                    part(4)?.parse()?,
                    &callback.id,
                    at,
                )
                .await?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                self.member_action_panel(&item, &language, at).await?
            }
            "memberhistory" => {
                ensure!(parts.len() == 3, "按鈕資料無效。");
                let page = part(2)?.parse::<usize>()?;
                let items = actions::history(&self.db, &self.scope(chat), actor, page).await?;
                let zone = timezone.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
                let mut rows: Vec<_> = items
                    .iter()
                    .take(8)
                    .map(|i| {
                        vec![ui::button(
                            format!(
                                "{} {} · {} {} · {}",
                                if i.state == "cancelled" {
                                    "✕"
                                } else if i.state == "confirmed" {
                                    "✓"
                                } else if i.expires <= at {
                                    "⌛"
                                } else {
                                    "○"
                                },
                                chrono::DateTime::from_timestamp(i.created_at, 0)
                                    .map(|d| d
                                        .with_timezone(&zone)
                                        .format("%m/%d %H:%M")
                                        .to_string())
                                    .unwrap_or_default(),
                                t(&language, &i.kind),
                                duration(&language, &i.kind, i.seconds),
                                ui::short(&i.target_label, 16)
                            ),
                            format!("memberstatus:{}", i.id),
                        )]
                    })
                    .collect();
                let mut nav = vec![];
                if page > 0 {
                    nav.push(ui::button(
                        t(&language, "previous"),
                        format!("memberhistory:{chat}:{}", page - 1),
                    ));
                }
                if items.len() > 8 {
                    nav.push(ui::button(
                        t(&language, "next"),
                        format!("memberhistory:{chat}:{}", page + 1),
                    ));
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                rows.push(vec![back(&language, chat)]);
                settings::cancel(&self.db, &self.tenant, actor).await?;
                ui::menu(
                    actor,
                    format!(
                        "📋 <b>{}</b>\n{}",
                        t(&language, "history"),
                        t(
                            &language,
                            if items.is_empty() {
                                "history_empty"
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
        effects.push(panel);
        Ok(effects)
    }
    pub(super) async fn member_input(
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
        // A typed target opens a panel, a typed duration records a proposal.
        self.require_manage_as(session.chat, actor, false).await?;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let panel = if session.field == "target" {
            // Forwarded numeric text is content, never the sender's identity.
            let target = if let Some(origin) = message.extra.get("forward_origin") {
                (origin["type"] == "user")
                    .then(|| origin["sender_user"]["id"].as_i64())
                    .flatten()
            } else {
                message.text().trim().parse::<i64>().ok()
            }
            .context("請輸入成員數字編號，或轉傳可辨識來源的成員訊息。")?;
            self.member_panel(session.chat, actor, target, &language)
                .await?
        } else {
            let (target, kind) = session.field.split_once(':').context("無效的成員輸入。")?;
            let seconds = manual::duration_seconds(message.text().trim())?;
            let item = actions::propose(
                self,
                session.chat,
                actor,
                target.parse()?,
                kind,
                seconds,
                &format!("input:{actor}:{}:{}", message.chat.id, message.message_id),
                at,
            )
            .await?;
            self.member_action_panel(&item, &language, at).await?
        };
        settings::cancel(&self.db, &self.tenant, actor).await?;
        Ok(vec![panel])
    }
}
