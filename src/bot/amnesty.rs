//! 解除 (10-26, the user: 「業主有權在機器人的私人對話中，透過輸入使用者
//! UID，直接解鎖所有整臺機器人、整臺伺服器上，這個人在每個羣組中被封鎖的
//! 情況。這就是一件特赦的概念」; 問答 the same day: lift the ban, the mute and
//! the blacklist). The bot's owners (on a clone, its buyer; an engineer
//! too) send `/amnesty`, or press 解除 on the 授權名單 page, and type a
//! member's number. The bot asks every group it serves where that member
//! stands now and shows what it would lift; confirmed within a minute, it
//! lifts all of it at once:
//!
//! - a ban, wherever they are banned (`only_if_banned`: nobody in a group
//!   is removed by it);
//! - a mute or any restriction of theirs, given back the group's own
//!   permissions; a challenge of 入群驗證 they are still answering passes
//!   instead (its pass gives the permissions back), and the flood queue
//!   lets them go;
//! - in each of those groups they are on record as released by hand
//!   (`auth::release`, as `/入群` does: 手動解除 lets them in unchallenged
//!   where the group chose so), and a pending AI self-service sum is
//!   forgotten (its end would mute them for good);
//! - the blacklist the bot reads: this bot's own entries, and the shared
//!   one of reaction review (on a clone, only the shared entries it made).
//!
//! Each lift is a job of its own, so that one group refusing stops none of
//! the others; each goes on that group's moderation log as the owner's,
//! source `amnesty`. Only what is a ban or a mute is lifted: warnings,
//! points and the like stay. The groups are this bot's (the deployment's
//! own bot, or one clone): a clone's groups are its buyer's alone.
use super::{
    engine::Engine,
    lang::{self, escape_html},
    operators,
    permission::{self, Permission},
    settings, ui,
};
use crate::{
    model::{Callback, Effect, Message, Scope, User},
    moderation::{auth, modlog::Entry},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The private command.
pub const COMMAND: &str = "/amnesty";
/// The typed number's session module.
pub const SESSION: &str = "amn_ui";
/// The page's callback prefix.
pub const PREFIX: &str = "amn:";
/// What a preview found, under the owner's own chat, until confirmed.
pub const PLAN: &str = "amnesty_plan";
/// How long a preview's confirmation stays valid.
pub const CONFIRM_SECONDS: i64 = 60;
/// Groups asked about at once.
const AT_ONCE: usize = 8;
/// Group names shown in a list before 「…等 N 個」.
const SHOWN: usize = 15;

/// Where one member stands on this bot: what a preview found, to lift once
/// confirmed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Plan {
    pub user: i64,
    /// Their name as last seen (or their number).
    pub name: String,
    /// Banned there: (group, title).
    pub banned: Vec<(i64, String)>,
    /// Muted, or restricted otherwise, there.
    pub muted: Vec<(i64, String)>,
    /// Banned or muted there, but the bot may not lift it (no right to ban
    /// users).
    pub stuck: Vec<(i64, String)>,
    /// Groups that would not say (the bot is out, or no administrator).
    pub unknown: Vec<(i64, String)>,
    /// Groups asked.
    pub checked: usize,
    /// On a blacklist this bot reads and may lift.
    pub blacklisted: bool,
    /// When it was found; 0: nothing waiting.
    pub at: i64,
}
impl Plan {
    /// Nothing to lift.
    pub fn is_empty(&self) -> bool {
        self.banned.is_empty() && self.muted.is_empty() && !self.blacklisted
    }
}
/// What a confirmed plan sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lifted {
    pub unbanned: usize,
    pub unmuted: usize,
    /// Challenges of 入群驗證 that passed in place of an unmute.
    pub passed: usize,
    /// Blacklist entries lifted.
    pub blacklist: u64,
    /// Groups the platform would not say about any more, at the time.
    pub skipped: usize,
}

/// The owner's own place for the plan.
fn place(tenant: &str, owner: i64) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: owner,
    }
}
/// The blacklist entries of `user` that `engine`'s bot reads and may lift:
/// its own, and the shared ones (reaction review's), all of them on the
/// deployment's own bot, those it made on a clone. The condition, and its
/// four values.
fn blacklist_clause() -> &'static str {
    "user_id=? AND active=1 AND (scope=? OR (scope='shared' AND (?=1 OR source_tenant=?)))"
}
/// Whether `text` is a member's number: digits alone, above 0.
pub fn number(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok().filter(|id| *id > 0)
}
/// Names of `chats`, at most [`SHOWN`], then how many more.
fn titles(language: &str, chats: &[(i64, String)]) -> String {
    let mut names: Vec<String> = chats
        .iter()
        .take(SHOWN)
        .map(|(chat, title)| {
            let title = title.trim();
            escape_html(&if title.is_empty() {
                chat.to_string()
            } else {
                ui::short(title, 24)
            })
        })
        .collect();
    if chats.len() > SHOWN {
        names.push(match language {
            "en" => format!("and {} more", chats.len() - SHOWN),
            "zh-CN" => format!("等 {} 个", chats.len()),
            _ => format!("等 {} 個", chats.len()),
        });
    }
    names.join(lang::choose(language, "、", "、", ", "))
}

impl Engine {
    /// The owners' (on a clone, its buyer's; an engineer's too).
    async fn amnesty_allowed(&self, user: i64) -> Result<()> {
        if !self.owned_by(user).await? {
            bail!("此指令只限業主使用。");
        }
        Ok(())
    }
    /// Where `user` stands in every group of this bot, asked of the platform
    /// now, and on its blacklist. A rate limit or a lost connection fails,
    /// to be tried again.
    pub async fn amnesty_plan(&self, user: i64, at: i64) -> Result<Plan> {
        let chats: Vec<(i64, String)> = sqlx::query_as(&self.db.sql(
            "SELECT chat_id,title FROM chats WHERE tenant=? AND active=1 AND chat_id<0 ORDER BY title,chat_id",
        ))
        .bind(&self.tenant)
        .fetch_all(&self.db.pool)
        .await?;
        let chats: Vec<(i64, String)> = chats
            .into_iter()
            .filter(|(chat, _)| self.access.chat(*chat))
            .collect();
        let mut plan = Plan {
            user,
            name: operators::known_name(self, user).await?,
            checked: chats.len(),
            at,
            ..Plan::default()
        };
        for batch in chats.chunks(AT_ONCE) {
            let asked = futures_util::future::join_all(batch.iter().map(|(chat, _)| async move {
                let member = self
                    .api
                    .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
                    .await;
                let status = match &member {
                    Ok(member) => member["status"].as_str().unwrap_or_default().to_owned(),
                    Err(_) => String::new(),
                };
                // The bot's own right, only where there is something to lift.
                let bot = if matches!(status.as_str(), "kicked" | "restricted") {
                    Some(
                        self.api
                            .call(
                                "getChatMember",
                                json!({"chat_id":chat,"user_id":self.bot_id}),
                            )
                            .await,
                    )
                } else {
                    None
                };
                (member, status, bot)
            }))
            .await;
            for ((chat, title), (member, status, bot)) in batch.iter().cloned().zip(asked) {
                match member {
                    Err(error) if error.refused() => {
                        plan.unknown.push((chat, title));
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                    Ok(_) => {}
                }
                let list = match status.as_str() {
                    "kicked" => &mut plan.banned,
                    "restricted" => &mut plan.muted,
                    _ => continue,
                };
                let may = match bot {
                    Some(Ok(bot)) => permission::allowed(&bot, Permission::Restrict),
                    Some(Err(error)) if error.refused() => false,
                    Some(Err(error)) => return Err(error.into()),
                    None => false,
                };
                if may {
                    list.push((chat, title));
                } else {
                    plan.stuck.push((chat, title));
                }
            }
        }
        let main = self.db.clone_buyer(&self.tenant).await?.is_none();
        let listed: i64 = sqlx::query_scalar(&self.db.sql(&format!(
            "SELECT COUNT(*) FROM blacklist WHERE {}",
            blacklist_clause()
        )))
        .bind(user)
        .bind(&self.tenant)
        .bind(i64::from(main))
        .bind(&self.tenant)
        .fetch_one(&self.db.pool)
        .await?;
        plan.blacklisted = listed > 0;
        Ok(plan)
    }
    /// Lift what `plan` found, as `actor`'s: each group's lift a job of its
    /// own, the blacklist at once, all on record. The owners' alone: the
    /// caller asks.
    pub async fn amnesty_lift(&self, actor: i64, plan: &Plan, at: i64) -> Result<Lifted> {
        let user = plan.user;
        let mut lifted = Lifted::default();
        for (chat, unban) in plan
            .banned
            .iter()
            .map(|(chat, _)| (*chat, true))
            .chain(plan.muted.iter().map(|(chat, _)| (*chat, false)))
        {
            let scope = self.scope(chat);
            // Released by hand, as `/入群` records it: 手動解除 lets them in
            // unchallenged where the group chose so.
            auth::release(&self.db, &scope, user, actor, at).await?;
            crate::floodgate::release(&self.db, &scope, user, at).await?;
            // A sum whose end would mute them for good.
            crate::moderation::ai::forget_appeal(self, chat, user).await?;
            // A challenge still being answered passes, and its pass gives
            // the group's permissions back.
            let passed = auth::pass_pending(&self.db, &scope, user, "amnesty", at)
                .await?
                .is_some();
            let mut effect = if unban {
                Effect::new(
                    "unbanChatMember",
                    json!({"chat_id":chat,"user_id":user,"only_if_banned":true}),
                )
            } else if passed {
                lifted.passed += 1;
                continue;
            } else {
                let info = match self.api.call("getChat", json!({"chat_id":chat})).await {
                    Ok(info) => info,
                    Err(error) if error.refused() => {
                        lifted.skipped += 1;
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                Effect::new(
                    "restrictChatMember",
                    json!({"chat_id":chat,"user_id":user,
                        "permissions":crate::content::group::normalized_permissions(&info["permissions"])?,
                        "use_independent_chat_permissions":true}),
                )
            };
            let action = if unban { "unban" } else { "unmute" };
            Entry::new(actor, user, action, "amnesty").attach(&mut effect)?;
            self.db
                .enqueue(
                    &format!("{}:amnesty:{user}:{chat}:{}:{action}", self.tenant, plan.at),
                    &scope,
                    "telegram",
                    &serde_json::to_value(effect)?,
                    at,
                )
                .await?;
            if unban {
                lifted.unbanned += 1;
            } else {
                lifted.unmuted += 1;
            }
        }
        if plan.blacklisted {
            let main = self.db.clone_buyer(&self.tenant).await?.is_none();
            lifted.blacklist = sqlx::query(&self.db.sql(&format!(
                "UPDATE blacklist SET active=0 WHERE {}",
                blacklist_clause()
            )))
            .bind(user)
            .bind(&self.tenant)
            .bind(i64::from(main))
            .bind(&self.tenant)
            .execute(&self.db.pool)
            .await?
            .rows_affected();
        }
        self.db
            .audit(
                &Scope {
                    tenant: self.tenant.clone(),
                    chat: 0,
                },
                actor,
                "amnesty",
                &json!({
                    "user": user,
                    "banned": plan.banned.iter().map(|(chat, _)| chat).collect::<Vec<_>>(),
                    "muted": plan.muted.iter().map(|(chat, _)| chat).collect::<Vec<_>>(),
                    "stuck": plan.stuck.iter().map(|(chat, _)| chat).collect::<Vec<_>>(),
                    "unknown": plan.unknown.iter().map(|(chat, _)| chat).collect::<Vec<_>>(),
                    "unbanned": lifted.unbanned,
                    "unmuted": lifted.unmuted,
                    "passed": lifted.passed,
                    "skipped": lifted.skipped,
                    "blacklist": lifted.blacklist,
                }),
            )
            .await?;
        Ok(lifted)
    }

    /// `/amnesty` in the private chat (`/amnesty <number>` goes straight
    /// to the preview). Anyone else is told it is the owners'.
    pub(super) async fn amnesty_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        self.amnesty_allowed(user.id).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let text = message.text();
        match text.split_whitespace().nth(1) {
            None => self.amnesty_prompt(user.id, language, None, at).await,
            Some(word) => match number(word) {
                Some(target) => Ok(vec![
                    self.amnesty_preview(user.id, target, language, at).await?,
                ]),
                None => {
                    self.amnesty_prompt(user.id, language, Some(not_a_number(language)), at)
                        .await
                }
            },
        }
    }
    /// The prompt for a number, its input open.
    async fn amnesty_prompt(
        &self,
        owner: i64,
        language: &str,
        notice: Option<&str>,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        settings::save_session(
            &self.db,
            &self.tenant,
            owner,
            &settings::Session {
                chat: 0,
                module: SESSION.into(),
                field: "user".into(),
                origin: None,
                sub: None,
            },
            at,
        )
        .await?;
        let text = format!(
            "{}🕊 <b>{}</b>\n\n{}",
            notice.map_or(String::new(), |n| format!("{n}\n\n")),
            tr("解除（特赦）", "解除（特赦）", "Amnesty"),
            tr(
                "請發送要解除的使用者編號（純數字）。\n\n機器人會查他在所有群的狀態，確認後一次解除：封禁、禁言（含入群驗證的等待），並移出黑名單。警告與積分不變。",
                "请发送要解除的用户编号（纯数字）。\n\n机器人会查他在所有群的状态，确认后一次解除：封禁、禁言（含入群验证的等待），并移出黑名单。警告与积分不变。",
                "Send the number (digits only) of the member to release.\n\nThe bot looks them up in every group and, once you confirm, lifts it all at once: bans, mutes (the wait of join verification too) and the blacklist. Warnings and points stay.",
            )
        );
        Ok(vec![ui::menu(
            owner,
            text,
            vec![vec![ui::button(
                format!("✖️ {}", tr("取消", "取消", "Cancel")),
                format!("{PREFIX}0:cancel"),
            )]],
        )])
    }
    /// The number typed in the input.
    pub(super) async fn amnesty_input(
        &self,
        _session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let owner = message.from.as_ref().context("缺少使用者。")?.id;
        self.amnesty_allowed(owner).await?;
        let (language, _) = self.db.preferences(&self.tenant, owner).await?;
        let Some(target) = number(&message.text()) else {
            return self
                .amnesty_prompt(owner, &language, Some(not_a_number(&language)), at)
                .await;
        };
        settings::cancel(&self.db, &self.tenant, owner).await?;
        Ok(vec![
            self.amnesty_preview(owner, target, &language, at).await?,
        ])
    }
    /// Look `target` up, keep the plan for the confirmation, and show it.
    async fn amnesty_preview(
        &self,
        owner: i64,
        target: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let plan = self.amnesty_plan(target, at).await?;
        let place = place(&self.tenant, owner);
        self.db.put_settings(&place, PLAN, &plan).await?;
        let (_, revision): (Plan, i64) = self.db.settings_snapshot(&place, PLAN).await?;
        let mut text = format!(
            "🕊 <b>{}</b>\n\n{}{} <code>{target}</code>",
            tr("解除（特赦）", "解除（特赦）", "Amnesty"),
            tr("對象：", "对象：", "Member: "),
            escape_html(&plan.name),
        );
        let mut lines = vec![];
        if !plan.banned.is_empty() {
            lines.push(format!(
                "• {}{}",
                tr("解除封禁：", "解除封禁：", "Unban in: "),
                titles(language, &plan.banned)
            ));
        }
        if !plan.muted.is_empty() {
            lines.push(format!(
                "• {}{}",
                tr("解除禁言：", "解除禁言：", "Unmute in: "),
                titles(language, &plan.muted)
            ));
        }
        if plan.blacklisted {
            lines.push(format!(
                "• {}",
                tr("移出黑名單", "移出黑名单", "Off the blacklist")
            ));
        }
        if lines.is_empty() {
            // Where the bot could not ask, or may not lift, it does not say
            // they are held nowhere.
            text.push_str(&format!(
                "\n\n{}",
                if plan.stuck.is_empty() && plan.unknown.is_empty() {
                    tr(
                        "他目前沒有在任何群被封禁或禁言，也不在黑名單上。",
                        "他目前没有在任何群被封禁或禁言，也不在黑名单上。",
                        "They are banned or muted in no group, and on no blacklist.",
                    )
                } else {
                    tr(
                        "機器人能解除的群裡，他都沒有被封禁或禁言，也不在黑名單上。",
                        "机器人能解除的群里，他都没有被封禁或禁言，也不在黑名单上。",
                        "In the groups the bot can lift in, they are neither banned nor muted, and on no blacklist.",
                    )
                }
            ));
        } else {
            text.push_str(&format!(
                "\n\n{}\n{}",
                tr("將會：", "将会：", "This will:"),
                lines.join("\n")
            ));
        }
        if !plan.stuck.is_empty() {
            text.push_str(&format!(
                "\n\n⚠️ {}{}",
                tr(
                    "機器人在這些群沒有「封鎖使用者」權限，解不了：",
                    "机器人在这些群没有「封禁用户」权限，解不了：",
                    "The bot may not ban users here, so it cannot lift: ",
                ),
                titles(language, &plan.stuck)
            ));
        }
        if !plan.unknown.is_empty() {
            text.push_str(&format!(
                "\n\n{}{}",
                tr(
                    "查不到（機器人不在群裡或不是管理員）：",
                    "查不到（机器人不在群里或不是管理员）：",
                    "Not known (the bot is out, or no administrator): ",
                ),
                titles(language, &plan.unknown)
            ));
        }
        text.push_str(&format!(
            "\n\n{}",
            match language {
                "en" => format!("{} groups looked at.", plan.checked),
                "zh-CN" => format!("共查了 {} 个群。", plan.checked),
                _ => format!("共查了 {} 個群。", plan.checked),
            }
        ));
        let rows = if plan.is_empty() {
            vec![vec![
                ui::button(
                    format!("🔁 {}", tr("換一個編號", "换一个编号", "Another number")),
                    format!("{PREFIX}{revision}:new"),
                ),
                ui::button(
                    format!("✖️ {}", tr("關閉", "关闭", "Close")),
                    format!("{PREFIX}{revision}:cancel"),
                ),
            ]]
        } else {
            text.push_str(&format!(
                "\n{}",
                match language {
                    "en" => format!("Confirm within {CONFIRM_SECONDS} seconds."),
                    "zh-CN" => format!("请在 {CONFIRM_SECONDS} 秒内按「确认解除」。"),
                    _ => format!("請在 {CONFIRM_SECONDS} 秒內按「確認解除」。"),
                }
            ));
            vec![vec![
                ui::button(
                    format!("✅ {}", tr("確認解除", "确认解除", "Confirm")),
                    format!("{PREFIX}{revision}:go"),
                ),
                ui::button(
                    format!("✖️ {}", tr("取消", "取消", "Cancel")),
                    format!("{PREFIX}{revision}:cancel"),
                ),
            ]]
        };
        Ok(ui::menu(owner, text, rows))
    }
    /// The page's buttons: `amn:<revision>:go | cancel | new`.
    pub(super) async fn amnesty_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let owner = callback.from.id;
        let (language, _) = self.db.preferences(&self.tenant, owner).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        self.amnesty_allowed(owner).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let (Some(revision), Some(action)) = (
            parts.get(1).and_then(|v| v.parse::<i64>().ok()),
            parts.get(2).copied(),
        ) else {
            bail!("按鈕資料無效。");
        };
        let place = place(&self.tenant, owner);
        let (plan, current): (Plan, i64) = self.db.settings_snapshot(&place, PLAN).await?;
        match action {
            "new" => {
                self.db.put_settings(&place, PLAN, &Plan::default()).await?;
                effects.extend(self.amnesty_prompt(owner, &language, None, at).await?);
            }
            "cancel" => {
                settings::cancel(&self.db, &self.tenant, owner).await?;
                self.db.put_settings(&place, PLAN, &Plan::default()).await?;
                effects.push(ui::menu(
                    owner,
                    format!(
                        "🕊 <b>{}</b>\n\n{}",
                        tr("解除（特赦）", "解除（特赦）", "Amnesty"),
                        tr("已取消。", "已取消。", "Cancelled.")
                    ),
                    vec![],
                ));
            }
            "go" => {
                // The plan shown, and still fresh: a later preview, a second
                // press or a minute gone asks for the number again.
                if current != revision || plan.at == 0 || plan.is_empty() {
                    return self
                        .amnesty_again(owner, &language, effects, "superseded", at)
                        .await;
                }
                if at > plan.at + CONFIRM_SECONDS {
                    return self
                        .amnesty_again(owner, &language, effects, "late", at)
                        .await;
                }
                // Taken first, so that a second press finds nothing.
                self.db.put_settings(&place, PLAN, &Plan::default()).await?;
                let lifted = self.amnesty_lift(owner, &plan, at).await?;
                let mut done = vec![];
                if lifted.unbanned > 0 {
                    done.push(match language.as_str() {
                        "en" => format!("unbanned in {} groups", lifted.unbanned),
                        "zh-CN" => format!("解除封禁 {} 个群", lifted.unbanned),
                        _ => format!("解除封禁 {} 個群", lifted.unbanned),
                    });
                }
                if lifted.unmuted + lifted.passed > 0 {
                    done.push(match language.as_str() {
                        "en" => format!("unmuted in {} groups", lifted.unmuted + lifted.passed),
                        "zh-CN" => format!("解除禁言 {} 个群", lifted.unmuted + lifted.passed),
                        _ => format!("解除禁言 {} 個群", lifted.unmuted + lifted.passed),
                    });
                }
                if lifted.blacklist > 0 {
                    done.push(
                        tr("已移出黑名單", "已移出黑名单", "taken off the blacklist").to_owned(),
                    );
                }
                let mut text = format!(
                    "🕊 <b>{}</b>\n\n✅ {} <code>{}</code>：{}",
                    tr("解除（特赦）", "解除（特赦）", "Amnesty"),
                    escape_html(&plan.name),
                    plan.user,
                    done.join(lang::choose(&language, "、", "、", ", "))
                );
                text.push_str(&format!(
                    "\n\n{}",
                    tr(
                        "幾秒內在各群完成；每個群的處置紀錄會記上這次解除。",
                        "几秒内在各群完成；每个群的处置记录会记上这次解除。",
                        "Done in each group within seconds; each group's moderation log records it.",
                    )
                ));
                if lifted.skipped > 0 {
                    text.push_str(&format!(
                        "\n⚠️ {}",
                        match language.as_str() {
                            "en" => format!(
                                "{} groups could not be reached just now; try again later.",
                                lifted.skipped
                            ),
                            "zh-CN" => {
                                format!(
                                    "有 {} 个群刚才查不到，没有解除，请稍后再试。",
                                    lifted.skipped
                                )
                            }
                            _ => format!(
                                "有 {} 個群剛才查不到，沒有解除，請稍後再試。",
                                lifted.skipped
                            ),
                        }
                    ));
                }
                effects.push(ui::menu(
                    owner,
                    text,
                    vec![vec![ui::button(
                        format!("🔁 {}", tr("再解除一位", "再解除一位", "Another member")),
                        format!("{PREFIX}0:new"),
                    )]],
                ));
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }
    /// A confirmation that no longer holds: why, and the prompt again.
    async fn amnesty_again(
        &self,
        owner: i64,
        language: &str,
        mut effects: Vec<Effect>,
        why: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let notice = match why {
            "late" => lang::choose(
                language,
                "⚠️ 確認逾時，請重新輸入編號。",
                "⚠️ 确认超时，请重新输入编号。",
                "⚠️ The confirmation timed out; send the number again.",
            ),
            _ => lang::choose(
                language,
                "⚠️ 這份預覽已經失效，請重新輸入編號。",
                "⚠️ 这份预览已经失效，请重新输入编号。",
                "⚠️ This preview no longer holds; send the number again.",
            ),
        };
        effects.extend(
            self.amnesty_prompt(owner, language, Some(notice), at)
                .await?,
        );
        Ok(effects)
    }
}
/// The prompt's notice for anything that is not a number.
fn not_a_number(language: &str) -> &'static str {
    lang::choose(
        language,
        "⚠️ 請發送純數字的使用者編號。",
        "⚠️ 请发送纯数字的用户编号。",
        "⚠️ Send the member's number, digits only.",
    )
}

/// The 授權名單 page's way in, for the owners.
pub fn button(language: &str) -> Value {
    ui::button(
        format!(
            "🕊 {}",
            lang::choose(language, "解除（特赦）", "解除（特赦）", "Amnesty")
        ),
        format!("{PREFIX}0:new"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_digits_alone() {
        assert_eq!(number(" 123456 "), Some(123456));
        assert_eq!(number("0"), None);
        assert_eq!(number("-5"), None);
        assert_eq!(number("@someone"), None);
        assert_eq!(number("12 34"), None);
        assert_eq!(number(""), None);
        assert_eq!(number("99999999999999999999"), None);
    }
}
