//! 處置紀錄 and 處置權限名單 in a group's private management panel (09-28
//! 使用者逐項核對). The records open from 群組&成員, beside the member list
//! (they concern members, whatever acted on them: a reply word, a command,
//! the member menu, a rule or the AI review; 反垃圾 keeps the reference bot's
//! layout); the list opens from the reply moderation settings (反垃圾 ·
//! 更多), whose words it grants. Either page opens for the administrators the
//! owner's control rules admit, from the short-lived member cache; the list
//! changes only for the owner, asked live each time.
use super::{
    emoji,
    engine::Engine,
    lang::{self, escape_html},
    settings, ui,
};
use crate::{
    bot::mentions::{self, Target},
    model::{Callback, Effect, Message, User},
    moderation::{
        moderators::{self, MAX_MODERATORS},
        modlog::{self, PAGE, Record},
    },
};
use anyhow::{Context, Result, bail, ensure};
use chrono::TimeZone;
use serde_json::json;
use std::collections::HashMap;

/// The session module of the two typed inputs: a member to filter the
/// records by (`filter`), and the list's lines (`list`).
pub const SESSION: &str = "mod_ui";
/// Lines one edit of the list takes.
const MAX_LIST_LINES: usize = 100;

pub fn handles(data: &str) -> bool {
    matches!(data.split(':').next(), Some("mlog" | "mods"))
}
/// A member as a list shows them: plain text (nobody is pinged), their name
/// and @username as last seen, else their id.
pub(crate) async fn known_name(engine: &Engine, user: i64) -> Result<String> {
    let body: Option<String> = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT body FROM users WHERE tenant=? AND user_id=?"),
    )
    .bind(&engine.tenant)
    .bind(user)
    .fetch_optional(&engine.db.pool)
    .await?;
    let Some(known) = body.and_then(|b| serde_json::from_str::<User>(&b).ok()) else {
        return Ok(user.to_string());
    };
    let name = format!("{} {}", known.first_name, known.last_name)
        .trim()
        .to_owned();
    Ok(match (name.is_empty(), known.username.is_empty()) {
        (true, true) => user.to_string(),
        (true, false) => format!("@{}", known.username),
        (false, true) => name,
        (false, false) => format!("{name} @{}", known.username),
    })
}
/// The member a typed filter names: an @username of someone the bot has
/// seen post, or a positive user id (the web's 處置紀錄 takes the same).
pub(crate) async fn member_of(engine: &Engine, text: &str) -> Result<Option<i64>> {
    Ok(match text.strip_prefix('@') {
        Some(name) => mentions::resolve(&engine.db, &engine.tenant, Target::Username(name.into()))
            .await?
            .map(|u| u.id),
        None => text.parse::<i64>().ok().filter(|id| *id > 0),
    })
}
/// What a filter that names nobody is told.
pub(crate) fn unknown_member(language: &str) -> &'static str {
    lang::choose(
        language,
        "找不到這位成員：請發送 @用戶名（對方要先在有機器人的群裡發過言）或用戶ID。",
        "找不到这位成员：请发送 @用户名（对方要先在有机器人的群里发过言）或用户ID。",
        "No such member: send an @username (they must have posted where the bot is) or a user id.",
    )
}
/// A length as the records say it: whole days, hours or minutes.
fn span(language: &str, seconds: i64) -> String {
    let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
    if seconds >= 86400 && seconds % 86400 == 0 {
        format!("{}{}", seconds / 86400, tr("天", "天", "d"))
    } else if seconds >= 3600 && seconds % 3600 == 0 {
        format!("{}{}", seconds / 3600, tr("小時", "小时", "h"))
    } else {
        format!("{}{}", (seconds + 30) / 60, tr("分鐘", "分钟", "min"))
    }
}
/// What was done, with how long where it lasts.
fn action_text(language: &str, record: &Record) -> String {
    let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
    let entry = &record.entry;
    let name = match entry.action.as_str() {
        "warn" => tr("⚠️ 警告", "⚠️ 警告", "⚠️ Warned"),
        "revoke" => tr("↩️ 撤銷警告", "↩️ 撤销警告", "↩️ Warning taken back"),
        "mute" => tr("🔇 禁言", "🔇 禁言", "🔇 Muted"),
        "unmute" => tr("🔊 解除禁言", "🔊 解除禁言", "🔊 Unmuted"),
        "ban" => tr("🚫 封禁", "🚫 封禁", "🚫 Banned"),
        "unban" => tr("✅ 解封", "✅ 解封", "✅ Unbanned"),
        "kick" => tr("👢 踢出", "👢 踢出", "👢 Kicked"),
        "bite" => tr("🐾 咬他", "🐾 咬他", "🐾 Bitten"),
        _ => tr("處置", "处置", "Action"),
    };
    if entry.seconds > 0 && matches!(entry.action.as_str(), "mute" | "ban" | "bite") {
        format!("{name} {}", span(language, entry.seconds))
    } else if entry.action == "mute" {
        // A mute without a length is one for good (AI 審核's 永久禁言,
        // 10-05): every other mute on record has its length.
        format!("{name} {}", tr("永久", "永久", "for good"))
    } else {
        name.to_owned()
    }
}
/// Who acted: a member by name, or the rule or review that acted alone.
fn automatic_actor(language: &str, source: &str) -> String {
    let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
    format!(
        "🤖 {}",
        match source {
            "words" => tr("違禁詞", "违禁词", "Banned words"),
            "spam" => tr("反垃圾", "反垃圾", "Anti-spam"),
            "speak" => tr("發言檢查", "发言检查", "Member checks"),
            "ai" => tr("AI 審核", "AI 审核", "AI review"),
            "nsfw" => tr("色情檢測", "色情检测", "NSFW check"),
            "reactlimit" => tr("表情回應上限", "表情回应上限", "Reaction limit"),
            "quickleave" => tr("閃退屏蔽", "闪退屏蔽", "Quick-leave ban"),
            "guest" => tr("訪客機器人封禁", "访客机器人封禁", "Guest bot ban"),
            "appeal" => tr("自助解封", "自助解封", "Self-service unmute"),
            _ => tr("機器人", "机器人", "The bot"),
        }
    )
}
fn moment(at: i64, zone: &str) -> String {
    let zone: chrono_tz::Tz = zone
        .parse()
        .or_else(|_| lang::default_timezone().parse())
        .unwrap_or(chrono_tz::UTC);
    chrono::Utc
        .timestamp_opt(at, 0)
        .single()
        .map(|t| t.with_timezone(&zone).format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
fn back(language: &str, data: String) -> Vec<serde_json::Value> {
    vec![ui::button(
        format!("« {}", ui::text(language, "back")),
        data,
    )]
}

impl Engine {
    /// 處置紀錄: ten records to a page, newest first, of everyone or of one
    /// member (by them or on them).
    async fn log_page(
        &self,
        chat: i64,
        destination: i64,
        (language, zone): (&str, &str),
        page: i64,
        member: Option<i64>,
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let scope = self.scope(chat);
        let (mut records, total) = modlog::page(&self.db, &scope, member, page, at).await?;
        // Past the last page (records aged out meanwhile): the last page left.
        let mut page = page.max(0);
        if records.is_empty() && page > 0 && total > 0 {
            page = (total - 1) / PAGE;
            records = modlog::page(&self.db, &scope, member, page, at).await?.0;
        }
        let mut text = format!(
            "{} <b>{}</b>\n\n{}",
            emoji::text("modlog"),
            tr("處置紀錄", "处置记录", "Moderation log"),
            tr(
                "本群最近 90 天的處置：警告、撤銷警告、禁言、解除禁言、封禁、解封、踢出、咬他。每頁 10 筆，新的在前。",
                "本群最近 90 天的处置：警告、撤销警告、禁言、解除禁言、封禁、解封、踢出、咬他。每页 10 条，新的在前。",
                "What was done to members here in the last 90 days: warnings and their revocation, mutes, unmutes, bans, unbans, kicks and bites. Ten to a page, newest first.",
            ),
        );
        if let Some(member) = member {
            text.push_str(&format!(
                "\n\n🔎 {}: {} <code>{member}</code>",
                tr("篩選成員", "筛选成员", "Member"),
                escape_html(&known_name(self, member).await?)
            ));
        }
        text.push_str(&format!("\n\n{}: {total}", tr("共", "共", "Records")));
        if records.is_empty() {
            text.push_str(&format!(
                "\n{}",
                tr("（沒有紀錄）", "（没有记录）", "(none)")
            ));
        }
        let mut names: HashMap<i64, String> = HashMap::new();
        for record in &records {
            let entry = &record.entry;
            for user in [entry.actor, entry.target] {
                if user != 0 && !names.contains_key(&user) {
                    let name = known_name(self, user).await?;
                    names.insert(user, name);
                }
            }
            let name = |user: i64| escape_html(&ui::short(&names[&user], 16));
            let actor = if entry.actor == 0 || entry.source == "appeal" {
                automatic_actor(language, &entry.source)
            } else {
                name(entry.actor)
            };
            text.push_str(&format!(
                "\n• <code>{}</code> {actor} · {} · {} <code>{}</code>",
                moment(record.at, zone),
                action_text(language, record),
                name(entry.target),
                entry.target
            ));
        }
        let filter = member.map_or(String::new(), |m| format!(":{m}"));
        let mut rows = vec![];
        let mut nav = vec![];
        if page > 0 {
            nav.push(ui::button(
                tr("上一頁", "上一页", "Previous"),
                format!("mlog:{chat}:{}{filter}", page - 1),
            ));
        }
        if total > (page + 1) * PAGE {
            nav.push(ui::button(
                tr("下一頁", "下一页", "Next"),
                format!("mlog:{chat}:{}{filter}", page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.push(vec![if member.is_some() {
            ui::button(
                format!("✖️ {}", tr("清除篩選", "清除筛选", "Clear filter")),
                format!("mlog:{chat}:0"),
            )
        } else {
            ui::button(
                format!("🔎 {}", tr("篩選成員", "筛选成员", "Filter by member")),
                format!("mlog:{chat}:find"),
            )
        }]);
        rows.push(back(language, format!("m:{chat}:memberwatch")));
        Ok(ui::menu(destination, text, rows))
    }
    /// 處置權限名單, `notice` heading the page: what an edit did, or why a
    /// click changed nothing (the click was acknowledged at pickup, so an
    /// alert would never show; see `ui::early_ack`).
    async fn moderators_page(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        notice: Option<&str>,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let listed = moderators::list(&self.db, &self.scope(chat)).await?;
        let mut text = format!(
            "{}{} <b>{}</b>\n\n{}\n\n{} ({}/{MAX_MODERATORS}):",
            notice.map_or(String::new(), |n| format!("{n}\n\n")),
            emoji::text("moderators"),
            tr("處置權限名單", "处置权限名单", "Moderator list"),
            tr(
                "名單裡的成員不必是管理員，也能在本群回覆訊息使用「警告、封、解、咬他、撤銷警告」（機器人要有封禁權限）。他們不能處置管理員，也不能處置名單裡的其他人。加白、移白、開關群、指令與設定只限能操作機器人的人（業主、授權名單）；開門預設只限業主（可以改成能操作機器人的人）。能操作機器人的人可以增刪這份名單。",
                "名单里的成员不必是管理员，也能在本群回复消息使用「警告、封、解、咬他、撤销警告」（机器人要有封禁权限）。他们不能处置管理员，也不能处置名单里的其他人。加白、移白、开关群、指令与设置只限能操作机器人的人（业主、授权名单）；开门默认只限业主（可以改成能操作机器人的人）。能操作机器人的人可以增删这份名单。",
                "Listed members, administrators or not, may reply with the words to warn, ban, unmute, bite and take a warning back here (the bot needs the right to ban). They cannot act on administrators or on one another. The whitelist words, opening and closing the group, commands and settings stay with whoever operates the bot (its owners, the authorized list); the door is the owners' by default (it may be opened to whoever operates the bot). Whoever operates the bot changes this list.",
            ),
            tr("名單", "名单", "List"),
            listed.len()
        );
        if listed.is_empty() {
            text.push_str(&format!("\n{}", tr("（空）", "（空）", "(empty)")));
        }
        let mut buttons = vec![];
        for user in &listed {
            let name = known_name(self, *user).await?;
            // Shortened, so fifty of the longest names (64+64, and a 32-letter
            // @username) still fit one message; the id tells them apart.
            text.push_str(&format!(
                "\n• {} <code>{user}</code>",
                escape_html(&ui::short(&name, 24))
            ));
            buttons.push(ui::button(
                format!("🗑 {}", ui::short(&name, 16)),
                format!("mods:{chat}:rm:{user}"),
            ));
        }
        let mut rows: Vec<Vec<serde_json::Value>> =
            buttons.chunks(2).map(|pair| pair.to_vec()).collect();
        rows.push(vec![emoji::button(
            "edit",
            tr("編輯名單", "编辑名单", "Edit the list"),
            format!("mods:{chat}:set"),
        )]);
        rows.push(back(language, format!("m:{chat}:spam:more")));
        // 控制權限 (10-08) lists this page too: a way back there.
        rows.push(vec![emoji::button(
            "permissions",
            ui::text(language, "permissions"),
            format!("perm:{chat}"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
    pub(super) async fn modlog_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        self.db.save_user(&self.tenant, &callback.from).await?;
        let (language, zone) = self.db.preferences(&self.tenant, actor).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        // These pages live in the actor's private chat.
        let destination = actor;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let chat: i64 = part(1)?.parse()?;
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        match (part(0)?, parts.get(2).copied()) {
            // mlog:<chat>:<page>[:<member>] | find
            ("mlog", Some("find")) => {
                self.require_manage_view(chat, actor, at).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        chat,
                        module: SESSION.into(),
                        field: "filter".into(),
                        origin: None,
                        sub: None,
                    },
                    at,
                )
                .await?;
                effects.push(ui::menu(
                    destination,
                    format!(
                        "🔎 <b>{}</b>\n\n{}",
                        tr("篩選成員", "筛选成员", "Filter by member"),
                        tr(
                            "請發送成員的 @用戶名 或用戶ID，只看他做的與對他做的處置。用 @用戶名 時，對方要先在有機器人的群裡發過言。",
                            "请发送成员的 @用户名 或用户ID，只看他做的与对他做的处置。用 @用户名 时，对方要先在有机器人的群里发过言。",
                            "Send the member's @username or user id to see only what they did or what was done to them. An @username works once the bot has seen them post.",
                        )
                    ),
                    vec![back(&language, format!("mlog:{chat}:0"))],
                ));
            }
            ("mlog", page) => {
                self.require_manage_view(chat, actor, at).await?;
                let page: i64 = page.unwrap_or("0").parse().context("按鈕資料無效。")?;
                let member = match parts.get(3) {
                    Some(member) => Some(member.parse::<i64>().context("按鈕資料無效。")?),
                    None => None,
                };
                settings::cancel(&self.db, &self.tenant, actor).await?;
                effects.push(
                    self.log_page(chat, destination, (&language, &zone), page, member, at)
                        .await?,
                );
            }
            // mods:<chat> | set | rm:<user>
            ("mods", None) => {
                self.require_manage_view(chat, actor, at).await?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                effects.push(
                    self.moderators_page(chat, destination, &language, None)
                        .await?,
                );
            }
            ("mods", Some("set")) => {
                moderators::require_owner(self, chat, actor).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        chat,
                        module: SESSION.into(),
                        field: "list".into(),
                        origin: None,
                        sub: None,
                    },
                    at,
                )
                .await?;
                effects.push(ui::menu(
                    destination,
                    format!(
                        "{} <b>{}</b>\n\n{}",
                        emoji::text("edit"),
                        tr("編輯處置權限名單", "编辑处置权限名单", "Edit the moderator list"),
                        tr(
                            "每行一個：<code>@用戶名</code> 或 <code>用戶ID</code> 加入名單，前面加 <code>-</code> 移出名單，例如：\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\n用 @用戶名 時，對方要先在有機器人的群裡發過言；找不到時請改用用戶ID。名單最多 50 人。",
                            "每行一个：<code>@用户名</code> 或 <code>用户ID</code> 加入名单，前面加 <code>-</code> 移出名单，例如：\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\n用 @用户名 时，对方要先在有机器人的群里发过言；找不到时请改用用户ID。名单最多 50 人。",
                            "One per line: <code>@username</code> or <code>user_id</code> adds to the list, a leading <code>-</code> removes, e.g.:\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\nAn @username works once the bot has seen them post; otherwise use the user id. The list holds at most 50.",
                        )
                    ),
                    vec![back(&language, format!("mods:{chat}"))],
                ));
            }
            ("mods", Some("rm")) => {
                moderators::require_owner(self, chat, actor).await?;
                let user: i64 = part(3)?.parse().context("按鈕資料無效。")?;
                let scope = self.scope(chat);
                let removed = moderators::remove(&self.db, &scope, user).await?;
                if removed {
                    self.db
                        .audit(
                            &scope,
                            actor,
                            "moderators_changed",
                            &json!({"added":[],"removed":[user]}),
                        )
                        .await?;
                }
                settings::cancel(&self.db, &self.tenant, actor).await?;
                let notice = if removed {
                    format!(
                        "✅ {} {}",
                        tr("已移出名單：", "已移出名单：", "Removed from the list:"),
                        escape_html(&known_name(self, user).await?)
                    )
                } else {
                    format!(
                        "⚠️ {}",
                        tr(
                            "這位成員已經不在名單裡了。",
                            "这位成员已经不在名单里了。",
                            "This member is not on the list any more.",
                        )
                    )
                };
                effects.push(
                    self.moderators_page(chat, destination, &language, Some(&notice))
                        .await?,
                );
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }
    /// A typed member to filter the records by, or the list's lines.
    pub(super) async fn modlog_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = message.from.as_ref().context("缺少操作者。")?.id;
        let chat = session.chat;
        let (language, zone) = self.db.preferences(&self.tenant, actor).await?;
        let destination = message.chat.id;
        let text = message.text();
        let text = text.trim();
        let panel = match session.field.as_str() {
            "filter" => {
                self.require_manage_view(chat, actor, at).await?;
                let Some(member) = member_of(self, text).await? else {
                    // A mistake gets one hint and the prompt stays open.
                    return Ok(vec![Effect::message(
                        destination,
                        unknown_member(&language),
                    )]);
                };
                self.log_page(chat, destination, (&language, &zone), 0, Some(member), at)
                    .await?
            }
            "list" => {
                // Asked live at every change: the owner only.
                moderators::require_owner(self, chat, actor).await?;
                let mut words = text
                    .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'))
                    .filter(|e| !e.is_empty());
                // A "-" standing alone (`- @someone`) removes the one after
                // it: split apart, the name would otherwise be added.
                let mut entries: Vec<String> = vec![];
                while let Some(word) = words.next() {
                    entries.push(match word {
                        "-" => words
                            .next()
                            .map_or(word.to_owned(), |next| format!("-{next}")),
                        _ => word.to_owned(),
                    });
                }
                if entries.is_empty() {
                    return Ok(vec![Effect::message(
                        destination,
                        lang::choose(
                            &language,
                            "請發送 @用戶名 或用戶ID，每行一個；前面加 - 表示移出。",
                            "请发送 @用户名 或用户ID，每行一个；前面加 - 表示移出。",
                            "Send @usernames or user ids, one per line; a leading - removes.",
                        ),
                    )]);
                }
                ensure!(entries.len() <= MAX_LIST_LINES, "一次最多處理 100 個。");
                self.apply_moderators(chat, destination, &language, actor, &entries, at)
                    .await?
            }
            _ => bail!("未知的處置輸入。"),
        };
        settings::cancel(&self.db, &self.tenant, actor).await?;
        Ok(vec![panel])
    }
    /// Apply typed entries one by one (`@name` or an id adds, a leading `-`
    /// removes) and show the list headed by what they did.
    async fn apply_moderators(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        actor: i64,
        entries: &[String],
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        // The list's own batch (the web page's too): same entries, same
        // record, the owner asked again live.
        let moderators::Applied {
            added,
            removed,
            unknown,
            full,
        } = moderators::apply(self, chat, actor, entries, at, None).await?;
        let mut notice = match language {
            "zh-CN" => format!("✅ 已加入 {} 人、移出 {} 人", added.len(), removed.len()),
            "en" => format!("✅ {} added, {} removed", added.len(), removed.len()),
            _ => format!("✅ 已加入 {} 人、移出 {} 人", added.len(), removed.len()),
        };
        if !unknown.is_empty() {
            notice.push_str(&format!(
                "\n⚠️ {}{}",
                tr(
                    "找不到（@用戶名要對方先在有機器人的群裡發過言；也可以改填用戶ID）：",
                    "找不到（@用户名要对方先在有机器人的群里发过言；也可以改填用户ID）：",
                    "Not found (an @username needs them to have posted where the bot is; or use the user id): ",
                ),
                escape_html(&ui::short(&unknown.join("、"), 200))
            ));
        }
        if !full.is_empty() {
            notice.push_str(&format!(
                "\n⚠️ {}{}",
                tr(
                    "名單已滿 50 人，沒有加入：",
                    "名单已满 50 人，没有加入：",
                    "The list is full (50); not added: ",
                ),
                escape_html(&ui::short(&full.join("、"), 200))
            ));
        }
        self.moderators_page(chat, destination, language, Some(&notice))
            .await
    }
}
