//! 統計 and 邀請連結 screens (reference screenshots 01.12.29 and 01.13.12) and
//! the group commands that go with them: /link, /stats, /stat, /stat_week and
//! /invite_rank.
use super::{
    engine::Engine,
    lang::{self, escape_html},
    settings, ui,
};
use crate::{
    content::delivery::AfterSend,
    engagement::{
        invites, lottery,
        stats::{self, Report},
    },
    model::{Callback, Effect, Message, Scope, User},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::TimeZone;
use serde_json::json;

/// Group replies to the statistics commands and /link go after this long.
pub const REPLY_SECONDS: i64 = 300;
/// How many top talkers /lottery lists under 活躍抽獎 (10-19).
pub const ACTIVITY_STANDING: i64 = 10;

pub fn handles(data: &str) -> bool {
    matches!(
        data.split(':').next(),
        Some("st" | "invexp" | "invclr" | "invrst")
    )
}
/// A member's name for a list: plain text (no mention, nobody is pinged),
/// shortened when very long.
fn listed(name: &str) -> String {
    let name: String = if name.chars().count() > 24 {
        name.chars().take(23).collect::<String>() + "..."
    } else {
        name.to_owned()
    };
    escape_html(&name)
}
fn medal(place: usize) -> String {
    match place {
        1 => "🥇".into(),
        2 => "🥈".into(),
        3 => "🥉".into(),
        n => format!("{n}."),
    }
}

impl Engine {
    pub(super) async fn chat_title(&self, chat: i64, language: &str) -> Result<String> {
        let title: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        Ok(title
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| ui::text(language, "untitled")))
    }

    /// The 統計 page: the reports in the reference layout.
    pub(super) async fn stats_hub(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let settings: stats::Settings = self.db.settings(&self.scope(chat), "stats").await?;
        let text = format!(
            "{} <b>[{}] {}</b>\n\n{}: {}",
            super::emoji::text("stats"),
            escape_html(&self.chat_title(chat, language).await?),
            tr("群組統計", "群组统计", "Group statistics"),
            tr("統計時區", "统计时区", "Time zone"),
            escape_html(&settings.timezone),
        );
        let report = |r: Report| {
            let (tw, cn, en) = r.names();
            ui::button(tr(tw, cn, en), format!("st:{chat}:{}", r.key()))
        };
        let heading = |tw, cn, en| ui::button(format!("▽ {} ▽", tr(tw, cn, en)), "noop");
        let rows = vec![
            vec![heading("發言統計", "发言统计", "Messages")],
            vec![report(Report::SpeechToday)],
            vec![report(Report::SpeechWeek), report(Report::SpeechDays)],
            vec![report(Report::SpeechMonth)],
            vec![heading("邀請統計", "邀请统计", "Invites")],
            vec![report(Report::InvitesToday), report(Report::InviteDays)],
            vec![heading("進退群統計", "进退群统计", "Joins and leaves")],
            vec![report(Report::MembersToday), report(Report::MemberDays)],
            vec![ui::button(
                format!("⚙ {}", tr("統計設定", "统计设置", "Settings")),
                format!("m:{chat}:stats"),
            )],
            vec![ui::button(
                format!("🏠 {}", tr("返回首頁", "返回首页", "Back to home")),
                format!("manage:{chat}"),
            )],
        ];
        Ok(ui::menu(destination, text, rows))
    }

    /// One report as HTML text, for the page and the group commands alike;
    /// its figures are `stats::report_data`'s, which the web page shows too.
    pub async fn stats_report(
        &self,
        chat: i64,
        report: Report,
        language: &str,
        at: i64,
    ) -> Result<String> {
        let scope = self.scope(chat);
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let data = stats::report_data(&self.db, &scope, self.bot_id, report, at).await?;
        let settings: stats::Settings = self.db.settings(&scope, "stats").await?;
        let zone = settings.zone();
        let date = |t: i64, format: &str| {
            zone.timestamp_opt(t, 0)
                .single()
                .map(|d| d.format(format).to_string())
                .unwrap_or_default()
        };
        let (tw, cn, en) = report.names();
        let mut text = format!(
            "{} <b>[{}] {}</b>\n",
            super::emoji::text("stats"),
            escape_html(&self.chat_title(chat, language).await?),
            tr(tw, cn, en)
        );
        let empty = tr("（暫無資料）", "（暂无数据）", "(nothing yet)");
        let unit_messages = tr("條", "条", "");
        let unit_people = tr("人", "人", "");
        let ranking = |text: &mut String, unit: &str| {
            if data.ranking.is_empty() {
                text.push_str(empty);
            }
            for (i, row) in data.ranking.iter().enumerate() {
                text.push_str(&format!(
                    "{} {} — {} {unit}\n",
                    medal(i + 1),
                    listed(&row.name),
                    row.count
                ));
            }
        };
        match report {
            Report::SpeechToday | Report::SpeechWeek | Report::SpeechMonth => {
                text.push_str(&format!(
                    "{} ~ {}（{}）\n\n",
                    date(data.from, "%m-%d"),
                    date(at, "%m-%d %H:%M"),
                    escape_html(&data.timezone)
                ));
                ranking(&mut text, unit_messages);
                text.push_str(&format!(
                    "\n{}: {} {unit_messages}",
                    tr("合計", "合计", "Total"),
                    data.total
                ));
            }
            Report::SpeechDays | Report::InviteDays => {
                let unit = if report == Report::SpeechDays {
                    unit_messages
                } else {
                    unit_people
                };
                text.push('\n');
                for day in &data.days {
                    text.push_str(&format!("{}: {} {unit}\n", day.label, day.count));
                }
                text.push_str(&format!(
                    "\n{}: {} {unit}",
                    tr("7日合計", "7日合计", "7-day total"),
                    data.total
                ));
            }
            Report::InvitesToday | Report::InvitesAll => {
                text.push('\n');
                ranking(&mut text, unit_people);
            }
            Report::MembersToday => {
                text.push_str(&format!(
                    "\n{}: {} {unit_people}　{}: {} {unit_people}\n\n",
                    tr("進群", "进群", "Joined"),
                    data.joined,
                    tr("退群", "退群", "Left"),
                    data.left,
                ));
                if data.moves.is_empty() {
                    text.push_str(empty);
                }
                for moved in &data.moves {
                    text.push_str(&format!(
                        "{} {} {}\n",
                        date(moved.at, "%H:%M"),
                        if moved.kind == "join" { "➕" } else { "➖" },
                        listed(&moved.name)
                    ));
                }
            }
            Report::MemberDays => {
                text.push('\n');
                for day in &data.days {
                    text.push_str(&format!(
                        "{}: ➕{}　➖{}\n",
                        day.label, day.joined, day.left
                    ));
                }
                text.push_str(&format!(
                    "\n{}: ➕{}　➖{}",
                    tr("7日合計", "7日合计", "7-day total"),
                    data.joined,
                    data.left
                ));
            }
        }
        Ok(text)
    }

    /// `st:{chat}` (the page), `st:{chat}:{report}`; `invexp`, `invclr` and
    /// `invrst` from the 邀請連結 page.
    pub(super) async fn stats_callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        let parts: Vec<_> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let chat: i64 = part(1)?.parse()?;
        let scope = self.scope(chat);
        self.require_manage_view(chat, actor, at).await?;
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        let invite_page = |language: &str| {
            let scope = scope.clone();
            let language = language.to_owned();
            async move {
                settings::panel_in_sub(&self.db, &scope, "invite", None, actor, &language).await
            }
        };
        let confirm = |text: String, yes: String| {
            ui::menu(
                actor,
                text,
                vec![
                    vec![ui::button(
                        format!("✅ {}", tr("確定", "确定", "Confirm")),
                        yes,
                    )],
                    vec![ui::button(
                        format!("« {}", ui::text(&language, "back")),
                        format!("m:{chat}:invite"),
                    )],
                ],
            )
        };
        match part(0)? {
            "st" => match parts.get(2) {
                None => effects.push(self.stats_hub(chat, actor, &language).await?),
                Some(key) => {
                    let text = self
                        .stats_report(chat, Report::parse(key)?, &language, at)
                        .await?;
                    effects.push(ui::menu(
                        actor,
                        text,
                        vec![vec![ui::button(
                            format!("« {}", ui::text(&language, "back")),
                            format!("st:{chat}"),
                        )]],
                    ));
                }
            },
            "invexp" => {
                let csv = invites::export(&self.db, &scope).await?;
                effects[0] = Effect::new(
                    "answerCallbackQuery",
                    json!({"callback_query_id":callback.id,"text":tr("已匯出，請查看檔案。", "已导出，请查看文件。", "Exported; see the file.")}),
                );
                effects.push(Effect::new(
                    "sendDocument",
                    json!({
                        "chat_id": actor,
                        "caption": format!(
                            "[{}] {}",
                            self.chat_title(chat, &language).await?,
                            tr("邀請統計", "邀请统计", "Invites")
                        ),
                        // A byte-order mark so spreadsheet programs read UTF-8.
                        "_upload": {"field":"document","filename":format!("invites-{}.csv", chat.unsigned_abs()),
                            "base64":STANDARD.encode(format!("\u{feff}{csv}"))},
                    }),
                ));
            }
            "invclr" if parts.get(2) == Some(&"yes") => {
                self.clear_invites(chat, actor, None).await?;
                effects.push(invite_page(&language).await?);
            }
            "invclr" => effects.push(confirm(
                format!(
                    "🗑 <b>{}</b>\n\n{}",
                    tr("清空邀請資料", "清空邀请数据", "Clear invite data"),
                    tr(
                        "所有成員的邀請人數歸零（連結照常可用）。確定清空？",
                        "所有成员的邀请人数归零（链接照常可用）。确定清空？",
                        "Every member's invite count goes back to zero (links keep working). Clear?",
                    )
                ),
                format!("invclr:{chat}:yes"),
            )),
            "invrst" if parts.get(2) == Some(&"yes") => {
                let jobs = format!("{}:invrevoke:{chat}:{at}", self.tenant);
                self.reset_invites(chat, actor, &jobs, None, at).await?;
                effects.push(invite_page(&language).await?);
            }
            "invrst" => effects.push(confirm(
                format!(
                    "🧹 <b>{}</b>\n\n{}",
                    tr("重置連結", "重置链接", "Reset links"),
                    tr(
                        "所有成員的專屬連結會失效，需要重新發送 /link 取得新連結（邀請人數保留）。確定重置？",
                        "所有成员的专属链接会失效，需要重新发送 /link 获取新链接（邀请人数保留）。确定重置？",
                        "Every member's link stops working; they send /link for a new one (counts stay). Reset?",
                    )
                ),
                format!("invrst:{chat}:yes"),
            )),
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }

    /// 邀請連結's 清空資料 (the page's button and the web page alike): every
    /// member's invite count back to zero, the links kept; asked live, and
    /// put on record (`source` "web" from the web page).
    pub(crate) async fn clear_invites(
        &self,
        chat: i64,
        actor: i64,
        source: Option<&str>,
    ) -> Result<()> {
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        invites::clear(&self.db, &scope).await?;
        let body = match source {
            Some(source) => json!({ "source": source }),
            None => json!({}),
        };
        self.db
            .audit(&scope, actor, "invite_cleared", &body)
            .await?;
        Ok(())
    }
    /// 邀請連結's 重置連結: every personal link forgotten and its revoking
    /// queued for Telegram (jobs `{jobs}:{n}`); asked live and put on record.
    /// How many links were revoked.
    pub(crate) async fn reset_invites(
        &self,
        chat: i64,
        actor: i64,
        jobs: &str,
        source: Option<&str>,
        at: i64,
    ) -> Result<usize> {
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        let links = invites::reset(&self.db, &scope).await?;
        for (i, link) in links.iter().enumerate() {
            self.db
                .enqueue(
                    &format!("{jobs}:{i}"),
                    &scope,
                    "telegram",
                    &serde_json::to_value(Effect::new(
                        "revokeChatInviteLink",
                        json!({"chat_id":chat,"invite_link":link}),
                    ))?,
                    at,
                )
                .await?;
        }
        let mut body = json!({"links":links.len()});
        if let Some(source) = source {
            body["source"] = json!(source);
        }
        self.db
            .audit(&scope, actor, "invite_links_reset", &body)
            .await?;
        Ok(links.len())
    }

    /// A group reply that goes after [`REPLY_SECONDS`].
    fn group_reply(chat: i64, text: String) -> Result<Effect> {
        let mut reply = Effect::new(
            "sendMessage",
            json!({"chat_id":chat,"text":text,"parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}}),
        );
        AfterSend {
            delete_after: REPLY_SECONDS,
            ..Default::default()
        }
        .attach(&mut reply)?;
        Ok(reply)
    }

    /// /link: the member's own invite link and how many it has brought in.
    pub(super) async fn link_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        ensure!(message.chat.is_group(), "請在群組內使用 /link。");
        let scope = self.scope(message.chat.id);
        let text = self.link_reply(&scope, user, language, at).await?;
        // 自動刪除's 邀請連結訊息 (10-01): on, the answer goes after a while;
        // off, it stays. (The command itself goes at once either way.)
        let delete: crate::content::message::DeleteSettings =
            self.db.settings(&scope, "delete").await?;
        let mut reply = Effect::new(
            "sendMessage",
            json!({"chat_id":scope.chat,"text":text,"parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}}),
        );
        if delete.invite_link {
            AfterSend {
                delete_after: delete.invite_link_after,
                ..Default::default()
            }
            .attach(&mut reply)?;
        }
        Ok(vec![reply])
    }
    /// 邀請抽獎's button (09-30): /link's answer for `group`, in the
    /// member's private chat, for a member of that group.
    pub(super) async fn link_private(
        &self,
        group: i64,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let reply = |text: String| {
            vec![Effect::new(
                "sendMessage",
                json!({"chat_id":user.id,"text":text,"parse_mode":"HTML",
                    "link_preview_options":{"is_disabled":true}}),
            )]
        };
        let title: Option<String> = if group < 0 && self.access.chat(group) {
            sqlx::query_scalar(
                &self
                    .db
                    .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=? AND active=1"),
            )
            .bind(&self.tenant)
            .bind(group)
            .fetch_optional(&self.db.pool)
            .await?
        } else {
            None
        };
        let Some(title) = title else {
            return Ok(reply(
                tr(
                    "找不到這個群組。",
                    "找不到这个群组。",
                    "This group was not found.",
                )
                .to_owned(),
            ));
        };
        let member = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":user.id}))
            .await?;
        if !super::engine::is_member(&member) {
            return Ok(reply(
                tr(
                    "請先加入群組，再領取邀請連結。",
                    "请先加入群组，再领取邀请链接。",
                    "Join the group first, then get your invite link.",
                )
                .to_owned(),
            ));
        }
        let text = self
            .link_reply(&self.scope(group), user, language, at)
            .await?;
        Ok(reply(format!("「{}」\n{text}", escape_html(&title))))
    }
    /// What /link answers with: the member's link, how many it has brought
    /// in, till when it works and, while 邀請抽獎 is on, their count in it
    /// (09-30); or why there is no link.
    async fn link_reply(
        &self,
        scope: &Scope,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<String> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let settings: invites::Settings = self.db.settings(scope, "invite").await?;
        if !settings.enabled {
            return Ok(tr(
                "本群尚未開啟邀請連結。",
                "本群尚未开启邀请链接。",
                "Invite links are off in this group.",
            )
            .to_owned());
        }
        let link = match invites::personal_link(self, scope, user.id, &settings, at).await {
            Ok(link) => link,
            Err(error) => {
                tracing::warn!(error = %error, "invite link not created");
                return Ok(tr(
                    "無法建立邀請連結：請管理員確認機器人有「邀請使用者」權限。",
                    "无法创建邀请链接：请管理员确认机器人有「邀请用户」权限。",
                    "Could not create the link: the bot needs the invite-users right.",
                )
                .to_owned());
            }
        };
        let count = invites::invited(&self.db, scope, user.id).await?;
        let name = format!("{} {}", user.first_name, user.last_name)
            .trim()
            .to_owned();
        let mut lines = vec![
            format!(
                "🔗 <a href=\"tg://user?id={}\">{}</a> {}",
                user.id,
                escape_html(&name),
                tr(
                    "的專屬邀請連結：",
                    "的专属邀请链接：",
                    "— your invite link:"
                )
            ),
            escape_html(&link),
            String::new(),
            format!(
                "{}: {count} {}",
                tr("已邀請", "已邀请", "Brought in"),
                tr("人", "人", "")
            ),
        ];
        let expires: i64 =
            sqlx::query_scalar(&self.db.sql(
                "SELECT expires_at FROM invite_links WHERE tenant=? AND chat_id=? AND user_id=?",
            ))
            .bind(&self.tenant)
            .bind(scope.chat)
            .bind(user.id)
            .fetch_optional(&self.db.pool)
            .await?
            .unwrap_or(0);
        if expires > 0 {
            let zone = self
                .db
                .settings::<stats::Settings>(scope, "stats")
                .await?
                .zone();
            lines.push(format!(
                "{}: {}",
                tr("連結有效至", "链接有效至", "Valid until"),
                zone.timestamp_opt(expires, 0)
                    .single()
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default()
            ));
        }
        // 邀請抽獎 under way (09-30, the 业主「没有统计邀请」): the count so far.
        if let Some((contest, invited)) =
            lottery::invite_progress(&self.db, scope, user.id, at).await?
        {
            lines.push(String::new());
            lines.push(format!("🎁 {}", escape_html(&contest.title)));
            lines.push(format!(
                "{}: {invited} {}（{} {}）",
                tr(
                    "本次活動成功邀請",
                    "本次活动成功邀请",
                    "Brought in during this contest"
                ),
                tr("人", "人", ""),
                tr("截止", "截止", "ends"),
                contest.deadline_text()
            ));
        }
        Ok(lines.join("\n"))
    }

    /// /lottery (09-30, the user: 「需要一个指令可以看当前进行抽奖的状态」): the
    /// group's lotteries under way; 邀請抽獎 with its standing so far, the
    /// others with their entries. For whom the owner allowed, as 警告 and 封
    /// (the user: 「跟警告封同一个名单」): the owner, 授權名單 and 處置權限名單;
    /// an administrator outside them is told, anyone else gets nothing (as
    /// /ban). The answer and the command go after the group's time (抽獎設定,
    /// 1 minute unless changed; 0 keeps them).
    pub(super) async fn lottery_status(
        &self,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        ensure!(message.chat.is_group(), "請在群組內查詢抽獎。");
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let scope = self.scope(message.chat.id);
        if !(self.authorized(scope.chat, user.id, at).await?
            || crate::moderation::moderators::listed(&self.db, &scope, user.id).await?)
        {
            if !self.sender_is_admin(scope.chat, user.id, at).await? {
                return Ok(vec![]);
            }
            let mut hint = Effect::message(
                scope.chat,
                tr(
                    "只有業主、授權名單和處置權限名單裡的人可以用 /lottery。",
                    "只有业主、授权名单和处置权限名单里的人可以用 /lottery。",
                    "Only the owner and the people on the authorized or moderator list may use /lottery.",
                ),
            );
            AfterSend {
                delete_after: crate::moderation::manual::REFUSAL_SECONDS,
                ..Default::default()
            }
            .attach(&mut hint)?;
            return Ok(vec![hint]);
        }
        let settings: lottery::Settings = self.db.settings(&scope, "lottery").await?;
        let under_way = lottery::under_way(&self.db, &scope).await?;
        let mut lines = vec![];
        if under_way.is_empty() {
            lines.push(
                tr(
                    "本群目前沒有進行中的抽獎。",
                    "本群目前没有进行中的抽奖。",
                    "No lottery is under way in this group.",
                )
                .to_owned(),
            );
        }
        for (contest, entries) in &under_way {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            let kind = match contest.kind {
                lottery::Kind::Points => tr("積分", "积分", "points"),
                lottery::Kind::Activity => tr("活躍", "活跃", "activity"),
                lottery::Kind::Dice => tr("骰子", "骰子", "dice"),
                lottery::Kind::Report => tr("報到", "报到", "check-in"),
                lottery::Kind::Invite => tr("邀請", "邀请", "invite"),
                lottery::Kind::Talk => tr("發言排名", "发言排名", "top talkers"),
                lottery::Kind::General => tr("通用", "通用", "general"),
            };
            lines.push(format!(
                "🎁 <b>{}</b>（{kind}）",
                escape_html(&contest.title)
            ));
            if contest.kind.ranked() {
                // 邀請抽獎 (09-30) and 發言排名抽獎 (10-19): the standing so
                // far, as the draw would rank it now.
                let talk = contest.kind == lottery::Kind::Talk;
                lines.push(format!(
                    "{}：{}",
                    tr("截止", "截止", "Ends"),
                    contest.deadline_text()
                ));
                let shown = contest.winners.min(10) as i64;
                let standings = if talk {
                    lottery::talk_standings(&self.db, &scope, contest, shown, at).await?
                } else {
                    lottery::invite_standings(&self.db, &scope, contest, shown, at).await?
                };
                lines.push(
                    if talk {
                        tr(
                            "目前排名（發言數）：",
                            "目前排名（发言条数）：",
                            "Standing so far (messages):",
                        )
                    } else {
                        tr(
                            "目前排名（成功邀請人數）：",
                            "目前排名（成功邀请人数）：",
                            "Standing so far (successful invites):",
                        )
                    }
                    .to_owned(),
                );
                if standings.is_empty() {
                    lines.push(
                        if talk {
                            tr("還沒有人發言。", "还没有人发言。", "Nobody has spoken yet.")
                        } else {
                            tr(
                                "還沒有人成功邀請。",
                                "还没有人成功邀请。",
                                "Nobody has brought anyone in yet.",
                            )
                        }
                        .to_owned(),
                    );
                }
                for (index, (inviter, count)) in standings.iter().enumerate() {
                    // Names, not mentions: nobody is notified each time.
                    let name = match self.db.user(&self.tenant, *inviter).await? {
                        Some(u) => {
                            let name = format!("{} {}", u.first_name, u.last_name);
                            match name.trim() {
                                "" if !u.username.is_empty() => format!("@{}", u.username),
                                "" => inviter.to_string(),
                                name => name.to_owned(),
                            }
                        }
                        None => inviter.to_string(),
                    };
                    lines.push(format!(
                        "{}. {} — {count} {}",
                        index + 1,
                        escape_html(&ui::short(&name, 24)),
                        if talk {
                            tr("則", "条", "")
                        } else {
                            tr("人", "人", "")
                        }
                    ));
                }
            } else {
                if contest.closes_at > 0 {
                    lines.push(format!(
                        "{}：{}",
                        tr("開獎時間", "开奖时间", "Draw time"),
                        contest.deadline_text()
                    ));
                }
                if contest.draw_count > 0 {
                    lines.push(format!(
                        "{}：{}",
                        tr(
                            "達到參加人數即開獎",
                            "达到参加人数即开奖",
                            "Draw at entry count"
                        ),
                        contest.draw_count
                    ));
                }
                lines.push(format!(
                    "{}: {entries} {}",
                    tr("目前參加", "目前参加", "Entries so far"),
                    tr("人", "人", "")
                ));
                // 10-19, the 业主: 「这个发言抽奖能不能加上排名 … 不然看不到
                // 实际的发言排名」: 活躍抽獎's standing so far, the members
                // with the most messages since it was published (every
                // member, entered or not, counted as /stat_week counts). The
                // draw itself stays random among the entries; whether the
                // top talkers should win instead (09-30) is still with the
                // 业主.
                if contest.kind == lottery::Kind::Activity {
                    let rows = stats::speech_rank(
                        &self.db,
                        &scope,
                        self.bot_id,
                        (contest.published_at, at + 1),
                        ACTIVITY_STANDING,
                    )
                    .await?;
                    lines.push(
                        tr(
                            "目前發言排名（發布至今）：",
                            "目前发言排名（发布至今）：",
                            "Top talkers since it was published:",
                        )
                        .to_owned(),
                    );
                    if rows.is_empty() {
                        lines.push(
                            tr("還沒有人發言。", "还没有人发言。", "Nobody has spoken yet.")
                                .to_owned(),
                        );
                    }
                    let users: Vec<i64> = rows.iter().map(|(u, _)| *u).collect();
                    let names = stats::names(&self.db, &self.tenant, &users).await?;
                    for (index, ((_, count), name)) in rows.iter().zip(&names).enumerate() {
                        lines.push(format!(
                            "{} {} — {count} {}",
                            medal(index + 1),
                            listed(name),
                            tr("條", "条", "")
                        ));
                    }
                }
            }
        }
        let after = settings.status_delete_after;
        if after > 0 {
            lines.push(String::new());
            lines.push(format!(
                "（{}）",
                if after % 60 == 0 {
                    lang::choose(
                        language,
                        &format!("這則 {} 分鐘後自動刪除", after / 60),
                        &format!("这条 {} 分钟后自动删除", after / 60),
                        &format!("this goes in {} min", after / 60),
                    )
                    .to_owned()
                } else {
                    lang::choose(
                        language,
                        &format!("這則 {after} 秒後自動刪除"),
                        &format!("这条 {after} 秒后自动删除"),
                        &format!("this goes in {after} s"),
                    )
                    .to_owned()
                }
            ));
        }
        let mut reply = Effect::new(
            "sendMessage",
            json!({"chat_id":scope.chat,"text":lines.join("\n"),"parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}}),
        );
        if after > 0 {
            AfterSend {
                delete_after: after,
                ..Default::default()
            }
            .attach(&mut reply)?;
            // The command goes too.
            crate::content::delivery::delete_later(
                &self.db,
                &scope,
                message.message_id,
                at + after,
            )
            .await?;
        }
        Ok(vec![reply])
    }

    /// /stats, /stat, /stat_week and /invite_rank in a group.
    pub(super) async fn stats_command(
        &self,
        command: &str,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        ensure!(message.chat.is_group(), "請在群組內查詢統計。");
        let scope = self.scope(message.chat.id);
        let settings: stats::Settings = self.db.settings(&scope, "stats").await?;
        if !settings.members_query && !self.authorized(scope.chat, user.id, at).await? {
            return Ok(vec![]);
        }
        let text = match command {
            "/stats" => {
                self.stats_report(scope.chat, Report::SpeechToday, language, at)
                    .await?
            }
            "/stat_week" => {
                self.stats_report(scope.chat, Report::SpeechWeek, language, at)
                    .await?
            }
            "/invite_rank" => {
                self.stats_report(scope.chat, Report::InvitesAll, language, at)
                    .await?
            }
            _ => self.own_stats(&scope, user, language, at).await?,
        };
        Ok(vec![Self::group_reply(scope.chat, text)?])
    }

    /// /stat: the member's own numbers.
    async fn own_stats(
        &self,
        scope: &Scope,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<String> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let zone = self
            .db
            .settings::<stats::Settings>(scope, "stats")
            .await?
            .zone();
        let now = at + 1;
        let count = |from: i64| stats::member_messages(&self.db, scope, user.id, (from, now));
        let name = format!("{} {}", user.first_name, user.last_name)
            .trim()
            .to_owned();
        let unit = tr("條", "条", "");
        let lines: Vec<String> = vec![
            format!(
                "{} <b>{}</b> {}",
                super::emoji::text("stats"),
                escape_html(&name),
                tr("的發言統計", "的发言统计", "— your numbers")
            ),
            format!(
                "{}: {} {unit}",
                tr("今日", "今日", "Today"),
                count(stats::day_start(zone, at, 0)).await?
            ),
            format!(
                "{}: {} {unit}",
                tr("7日", "7日", "7 days"),
                count(stats::day_start(zone, at, 6)).await?
            ),
            format!(
                "{}: {} {unit}",
                tr("本月", "本月", "This month"),
                count(stats::month_start(zone, at)).await?
            ),
            format!(
                "{}: {} {}",
                tr("已邀請", "已邀请", "Brought in"),
                invites::invited(&self.db, scope, user.id).await?,
                tr("人", "人", "")
            ),
        ];
        Ok(lines.join("\n"))
    }
}
